use super::{
    NativeError,
    names::{self, Module},
    syntax::{self, Diagnostic, Program},
};
use std::{
    collections::HashMap,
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
    let start = main_path.canonicalize().unwrap_or_else(|_| main_path.to_path_buf());
    let mut loader = Loader {
        project: start.parent().unwrap_or(Path::new(".")).to_path_buf(),
        source_overrides,
        modules: Vec::new(),
        positions: HashMap::new(),
        stack: Vec::new(),
    };
    loader.load(main_path)?;
    let paths = loader
        .modules
        .iter()
        .map(|module| module.path.clone())
        .filter(|path| !path.to_string_lossy().starts_with("std::"))
        .collect();
    let sources: Vec<_> = loader
        .modules
        .iter()
        .map(|module| (module.path.clone(), module.source.clone()))
        .collect();
    let program = names::link(loader.modules).map_err(|failure| {
        let (path, source) = sources[failure.module].clone();
        NativeError::diagnostics(path, source, failure.diagnostics)
    })?;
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
/// `projects` are the folders of what is built. A package that ace fetched for
/// them is the one that every other package gets too, so that a program never
/// has two copies of one, with types that don't fit each other.
///
/// The compiler and xenith-analyzer both resolve imports here, so editor
/// features always see the modules a build would load. `std::` imports are the
/// caller's to handle.
pub fn resolve_import(projects: &[&Path], from: &Path, import_path: &str) -> Result<PathBuf, String> {
    let directory = from.parent().unwrap_or(Path::new("."));
    let local = directory.join(import_path).with_extension("xen");
    let manifest = find_manifest(directory);
    let head = import_path.split('/').next().unwrap_or(import_path);
    if let Some(manifest) = &manifest {
        let dependencies = manifest_dependencies(projects, manifest)?;
        if let Some(package) = dependencies.get(head) {
            if !package.join("xenith.toml").is_file() {
                if package.parent().is_some_and(|parent| parent.ends_with(FETCHED)) {
                    return Err(format!(
                        "the package `{head}` isn't here yet: run `ace build`, which fetches what {} needs",
                        manifest.display()
                    ));
                }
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

/// The packages that the file at `path` can import from, by name.
pub(super) fn dependencies_of(projects: &[&Path], path: &Path) -> HashMap<String, PathBuf> {
    find_manifest(path.parent().unwrap_or(Path::new(".")))
        .and_then(|manifest| manifest_dependencies(projects, &manifest).ok())
        .unwrap_or_default()
}

/// The `[dependencies]` of a manifest, each resolved to its package directory.
/// `name = { path = "..." }` is that folder. Any other form, such as `name = "1.2"`, is a
/// package that ace fetched into `.ace/packages`.
fn manifest_dependencies(projects: &[&Path], manifest: &Path) -> Result<HashMap<String, PathBuf>, String> {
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
        let path = match entry {
            toml::Value::String(_) => None,
            toml::Value::Table(entry) if entry.contains_key("path") => entry["path"].as_str(),
            toml::Value::Table(entry) if entry.contains_key("git") => None,
            _ => {
                return Err(format!(
                    "dependency `{name}` in {} needs a version or a path, like `{name} = \"1.0\"` or `{name} = {{ path = \"../{name}\" }}`",
                    manifest.display()
                ));
            }
        };
        let directory = match path {
            Some(path) => dependency_directory(path, base, home.as_deref()),
            None => fetched_package(projects, name, base),
        };
        resolved.insert(name.clone(), directory);
    }
    Ok(resolved)
}

/// Where ace puts the packages of a project, from its folder.
const FETCHED: &str = ".ace/packages";

/// The folder of a package that ace fetched. The packages of a project lie next to each other
/// in it, so those that a package needs itself are found further up. Those of `projects` come
/// first.
fn fetched_package(projects: &[&Path], name: &str, manifest_directory: &Path) -> PathBuf {
    let start = std::path::absolute(manifest_directory).unwrap_or_else(|_| manifest_directory.into());
    projects
        .iter()
        .copied()
        .chain([start.as_path()])
        .flat_map(Path::ancestors)
        .map(|folder| folder.join(FETCHED).join(name))
        .find(|folder| folder.join("xenith.toml").is_file())
        .unwrap_or_else(|| start.join(FETCHED).join(name))
}

/// A dependency path: absolute, under the home directory with `~/`, or
/// relative to the manifest that declares it.
fn dependency_directory(path: &str, manifest_directory: &Path, home: Option<&Path>) -> PathBuf {
    match (path.strip_prefix("~/").or_else(|| (path == "~").then_some("")), home) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => manifest_directory.join(path),
    }
}

/// Reads the files of a program, each after the modules that it imports.
struct Loader<'a> {
    /// The folder of the file that the program starts with.
    project: PathBuf,
    source_overrides: &'a HashMap<PathBuf, String>,
    modules: Vec<Module>,
    /// Where each module is in `modules`.
    positions: HashMap<PathBuf, usize>,
    /// The files being read, each imported by the one before it.
    stack: Vec<PathBuf>,
}

impl Loader<'_> {
    fn load(&mut self, path: &Path) -> Result<usize, NativeError> {
        let standard = path.to_str().and_then(|path| path.strip_prefix("std::"));
        let path = match standard {
            Some(_) => path.to_path_buf(),
            None => path.canonicalize().unwrap_or_else(|_| path.to_path_buf()),
        };
        if let Some(position) = self.positions.get(&path) {
            return Ok(*position);
        }
        if self.stack.contains(&path) {
            let chain: Vec<String> =
                self.stack.iter().chain([&path]).map(|item| item.display().to_string()).collect();
            let message = format!("circular native module import: {}", chain.join(" -> "));
            return Err(NativeError::diagnostics(
                path,
                String::new(),
                vec![Diagnostic {
                    message,
                    span: None,
                }],
            ));
        }
        let source = if let Some(name) = standard {
            standard_native_source(name)
                .ok_or_else(|| {
                    NativeError::NotImplemented(format!("unknown standard module `{name}`"))
                })?
                .to_string()
        } else if let Some(source) = self.source_overrides.get(&path) {
            source.clone()
        } else {
            fs::read_to_string(&path).map_err(NativeError::io)?
        };
        let program = parse_module(&path, &source)
            .map_err(|errors| NativeError::diagnostics(path.clone(), source.clone(), errors))?;

        self.stack.push(path.clone());
        let mut imports = Vec::new();
        for import in &program.imports {
            let imported = if import.path.starts_with("std::") {
                PathBuf::from(&import.path)
            } else {
                resolve_import(&[&self.project], &path, &import.path).map_err(|message| {
                    let problem = Diagnostic {
                        message,
                        span: None,
                    };
                    NativeError::diagnostics(path.clone(), source.clone(), vec![problem])
                })?
            };
            imports.push(self.load(&imported)?);
        }
        self.stack.pop();

        let position = self.modules.len();
        self.positions.insert(path.clone(), position);
        self.modules.push(Module {
            path,
            source,
            program,
            imports,
        });
        Ok(position)
    }
}

/// The standard modules, for editors.
pub(super) const STANDARD_MODULES: &[(&str, &str)] = &[
    ("bytes", "building, searching and cutting bytes"),
    ("cli", "command line options"),
    ("compress", "gzip, as browsers and other programs use it"),
    ("config", "KEY=VALUE configuration files"),
    ("crypto", "hashes, signatures and passwords"),
    ("decimal", "exact decimal numbers, for money"),
    ("db", "SQLite database access"),
    ("env", "process arguments and environment"),
    ("fs", "filesystem operations"),
    ("io", "standard input and output"),
    ("json", "JSON parsing and serialization"),
    ("net", "TCP connections and servers"),
    ("outcome", "results that can be a failure"),
    ("process", "subprocess execution"),
    ("random", "random numbers and bytes"),
    ("regex", "patterns that texts match"),
    ("shared", "numbers and messages that all workers share"),
    ("task", "running several things at a time"),
    ("text", "splitting, searching and changing text"),
    ("time", "clocks, dates and sleeping"),
    ("uuid", "identifiers that no other has"),
    ("types", "the names and fields of types"),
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
             export function run(program: string, arguments: list<string>) -> Outcome<ProcessOutput, ProcessError> { let result: tuple<i32, string, string, string> = process_run(program, arguments); if (len(result[3]) != 0) { return Outcome<ProcessOutput, ProcessError>::Fail(ProcessError { code: \"XEN-PROCESS\", message: result[3], help: \"check that the program exists and can be started\" }); } return Outcome<ProcessOutput, ProcessError>::Pass(ProcessOutput { status: result[0], stdout: result[1], stderr: result[2] }); }\n\
             export function become(program: string, arguments: list<string>) -> ProcessError { return ProcessError { code: \"XEN-PROCESS\", message: process_become(program, arguments), help: \"check that the program exists and can be started\" }; }",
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
             export function read_part(path: string, start: i64, length: i64) -> Outcome<bytes, FsError> { let result: tuple<bytes, string> = host_fs_read_part(path, start, length); if (len(result[1]) != 0) { return Outcome<bytes, FsError>::Fail(FsError { code: \"XEN-FS\", message: result[1], help: \"check that the path exists and is readable\" }); } return Outcome<bytes, FsError>::Pass(result[0]); }\n\
             export function modified(path: string) -> Outcome<i64, FsError> { let result: tuple<i64, string> = host_fs_modified(path); if (len(result[1]) != 0) { return Outcome<i64, FsError>::Fail(FsError { code: \"XEN-FS\", message: result[1], help: \"check that the path exists\" }); } return Outcome<i64, FsError>::Pass(result[0]); }\n\
             export function rename(path: string, new_path: string) -> Outcome<null, FsError> { let error: string = host_fs_rename(path, new_path); if (len(error) != 0) { return Outcome<null, FsError>::Fail(FsError { code: \"XEN-FS\", message: error, help: \"check that the path exists, and that the new one is in an existing directory of the same disk and isn't a directory with files\" }); } return Outcome<null, FsError>::Pass(null); }\n\
             export function list_dir(path: string) -> Outcome<list<string>, FsError> { let result: tuple<list<string>, string> = fs_list(path); if (len(result[1]) != 0) { return Outcome<list<string>, FsError>::Fail(FsError { code: \"XEN-FS\", message: result[1], help: \"check that the path is a readable directory\" }); } return Outcome<list<string>, FsError>::Pass(result[0]); }\n\
             export function create_dir(path: string) -> Outcome<null, FsError> { let error: string = fs_create_dir(path); if (len(error) != 0) { return Outcome<null, FsError>::Fail(FsError { code: \"XEN-FS\", message: error, help: \"check that the parent directory exists and is writable\" }); } return Outcome<null, FsError>::Pass(null); }\n\
             export function remove_dir(path: string) -> Outcome<null, FsError> { let error: string = fs_remove_dir(path); if (len(error) != 0) { return Outcome<null, FsError>::Fail(FsError { code: \"XEN-FS\", message: error, help: \"check that the directory exists and is empty\" }); } return Outcome<null, FsError>::Pass(null); }",
        ),
        "db" => Some(
            "export function open(path: string) -> i64 { return db_open(path); }\n\
             export function execute(handle: i64, sql: string) -> null { let error: string = db_exec(handle, sql); if (len(error) != 0) { panic(error); } return null; }\n\
             export function prepare(handle: i64, sql: string) -> i64 { return db_prepare(handle, sql); }\n\
             export function bind_i64(statement: i64, index: i32, value: i64) -> null { return db_bind_i64(statement, index, value); }\n\
             export function bind_f64(statement: i64, index: i32, value: f64) -> null { return db_bind_float(statement, index, value); }\n\
             export function bind_string(statement: i64, index: i32, value: string) -> null { return db_bind_string(statement, index, value); }\n\
             export function bind_bool(statement: i64, index: i32, value: bool) -> null { return db_bind_bool(statement, index, value); }\n\
             export function bind_null(statement: i64, index: i32) -> null { return db_bind_null(statement, index); }\n\
             export function step(statement: i64) -> bool { return db_step(statement); }\n\
             export function column_i64(statement: i64, column: i32) -> i64 { return db_column_i64(statement, column); }\n\
             export function column_f64(statement: i64, column: i32) -> f64 { return db_column_float(statement, column); }\n\
             export function column_string(statement: i64, column: i32) -> string { return db_column_string(statement, column); }\n\
             export function column_is_null(statement: i64, column: i32) -> bool { return db_column_is_null(statement, column); }\n\
             export function column_name(statement: i64, column: i32) -> string { return host_db_column_name(statement, column); }\n\
             export function row(statement: i64) -> list<Option<string>> { return host_db_row(statement); }\n\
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
             export function encode<T>(value: T) -> string { return serialize(value); }\n\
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
             export function f64_value(value: f64) -> Outcome<Value, JsonError> { let result: tuple<string, string> = json_float_text(value); if (len(result[1]) != 0) { return Outcome<Value, JsonError>::Fail(JsonError { code: \"XEN-JSON\", message: result[1], help: \"provide a finite floating-point value\" }); } return Outcome<Value, JsonError>::Pass(Value { raw: result[0] }); }\n\
             export function f64_value_or_panic(value: f64) -> Value { let result: tuple<string, string> = json_float_text(value); if (len(result[1]) != 0) { panic(result[1]); } return Value { raw: result[0] }; }\n\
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
             export function as_f64(value: Value) -> Outcome<f64, JsonError> { let result: tuple<f64, string> = json_float(value.raw); if (len(result[1]) != 0) { return Outcome<f64, JsonError>::Fail(JsonError { code: \"XEN-JSON\", message: result[1], help: \"check that the JSON value is a number\" }); } return Outcome<f64, JsonError>::Pass(result[0]); }\n\
             export function as_f64_or_panic(value: Value) -> f64 { let result: tuple<f64, string> = json_float(value.raw); if (len(result[1]) != 0) { panic(result[1]); } return result[0]; }\n\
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
             export function sleep_millis(milliseconds: i64) -> null { return time_sleep_millis(milliseconds); }\n\
             export struct DateTime { micros: i64 }\n\
             export struct DateParts { year: i32, month: i32, day: i32, hour: i32, minute: i32, second: i32, weekday: i32 }\n\
             export function DateTime::now() -> DateTime { return DateTime { micros: host_date_now() }; }\n\
             export function DateTime::from_unix(seconds: i64) -> DateTime { return DateTime { micros: seconds * 1000000i64 }; }\n\
             export function DateTime::from_text(text: string) -> Option<DateTime> { let read = host_date_read(text); if (!read[1]) return None; return Some(DateTime { micros: read[0] }); }\n\
             export function DateTime::to_text(date: DateTime) -> string { return host_date_text(date.micros); }\n\
             export function DateTime::compare(left: DateTime, right: DateTime) -> i32 { if (left.micros < right.micros) return -1; return left.micros > right.micros ? 1 : 0; }\n\
             export function DateTime::unix(date: DateTime) -> i64 { let seconds = date.micros / 1000000i64; return seconds * 1000000i64 > date.micros ? seconds - 1i64 : seconds; }\n\
             export function DateTime::parts(date: DateTime) -> DateParts { let parts = host_date_parts(date.micros); return DateParts { year: parts[0], month: parts[1], day: parts[2], hour: parts[3], minute: parts[4], second: parts[5], weekday: parts[6] }; }\n\
             export function DateTime::add_seconds(date: DateTime, seconds: i64) -> DateTime { return DateTime { micros: date.micros + seconds * 1000000i64 }; }\n\
             export function DateTime::add_days(date: DateTime, days: i32) -> DateTime { return DateTime { micros: date.micros + i64(days) * 86400000000i64 }; }\n\
             export function DateTime::seconds_since(date: DateTime, earlier: DateTime) -> i64 { return (date.micros - earlier.micros) / 1000000i64; }",
        ),
        "decimal" => Some(
            "export struct Decimal { units: i64, places: i32 }\n\
             function made(parts: tuple<i64, i32>) -> Decimal { return Decimal { units: parts[0], places: parts[1] }; }\n\
             function operate(name: string, left: Decimal, right: Decimal) -> Decimal { return made(host_decimal_operate(name, left.units, left.places, right.units, right.places)); }\n\
             export function Decimal::from_text(text: string) -> Option<Decimal> { let read = host_decimal_read(text); if (!read[2]) return None; return Some(Decimal { units: read[0], places: read[1] }); }\n\
             export function Decimal::of(text: string) -> Decimal { let read = host_decimal_read(text); if (!read[2]) panic(\"`{text}` is not a decimal number\"); return Decimal { units: read[0], places: read[1] }; }\n\
             export function Decimal::whole(number: i64) -> Decimal { return made(host_decimal_operate(\"+\", number, 0, 0i64, 0)); }\n\
             export function Decimal::to_text(number: Decimal) -> string { return host_decimal_text(number.units, number.places, 0); }\n\
             export function Decimal::add(left: Decimal, right: Decimal) -> Decimal { return operate(\"+\", left, right); }\n\
             export function Decimal::subtract(left: Decimal, right: Decimal) -> Decimal { return operate(\"-\", left, right); }\n\
             export function Decimal::multiply(left: Decimal, right: Decimal) -> Decimal { return operate(\"*\", left, right); }\n\
             export function Decimal::divide(left: Decimal, right: Decimal) -> Decimal { return operate(\"/\", left, right); }\n\
             export function Decimal::compare(left: Decimal, right: Decimal) -> i32 { if (left.places == right.places) { if (left.units < right.units) return -1; return left.units > right.units ? 1 : 0; } let order = host_decimal_operate(\"<\", left.units, left.places, right.units, right.places)[0]; if (order < 0i64) return -1; return order > 0i64 ? 1 : 0; }\n\
             export function Decimal::round(number: Decimal, places: i32) -> Decimal { return made(host_decimal_round(number.units, number.places, places)); }\n\
             export function Decimal::fixed(number: Decimal, places: i32) -> string { let rounded = Decimal::round(number, places); return host_decimal_text(rounded.units, rounded.places, places); }\n\
             export function Decimal::to_f64(number: Decimal) -> f64 { return host_decimal_float(number.units, number.places); }",
        ),
        "uuid" => Some(
            "export struct Uuid { text: string }\n\
             export function Uuid::new() -> Uuid { return Uuid { text: host_uuid_new() }; }\n\
             export function Uuid::from_text(text: string) -> Option<Uuid> { let read = host_uuid_read(text); if (len(read) == 0) return None; return Some(Uuid { text: read }); }\n\
             export function Uuid::to_text(id: Uuid) -> string { return id.text; }",
        ),
        "regex" => Some(include_str!("regex.xen")),
        "types" => Some(
            "export struct AliasInfo { name: string, arguments: list<string> }\n\
             export struct FieldInfo { name: string, holds: string, aliases: list<AliasInfo>, constant: bool, default: Option<string> }\n\
             export struct Fields<T, V> { values: map<string, V> }\n\
             export function fields_of<T>() -> list<FieldInfo> { return type_fields<T>(); }\n\
             export function name_of<T>() -> string { return type_name<T>(); }\n\
             export function id_of<T>() -> string { return type_id<T>(); }",
        ),
        "random" => Some(
            "export function integer(minimum: i64, maximum: i64) -> i64 { return random_integer(minimum, maximum); }\n\
             export function byte_array(length: i64) -> bytes { return random_bytes(length); }",
        ),
        "compress" => Some(
            "export struct CompressError { code: string, message: string, help: string }\n\
             grab { Outcome } from \"std::outcome\";\n\
             export function gzip(data: bytes) -> Outcome<bytes, CompressError> { let result: tuple<bytes, string> = host_compress_gzip(data); if (len(result[1]) != 0) { return Outcome<bytes, CompressError>::Fail(CompressError { code: \"XEN-COMPRESS\", message: result[1], help: \"check that zlib is installed\" }); } return Outcome<bytes, CompressError>::Pass(result[0]); }\n\
             export function gunzip(data: bytes, limit: i64) -> Outcome<bytes, CompressError> { let result: tuple<bytes, string> = host_compress_gunzip(data, limit); if (len(result[1]) != 0) { return Outcome<bytes, CompressError>::Fail(CompressError { code: \"XEN-COMPRESS\", message: result[1], help: \"check that the data is whole gzip data within the limit\" }); } return Outcome<bytes, CompressError>::Pass(result[0]); }",
        ),
        "crypto" => Some(
            "export function md5(data: bytes) -> bytes { return host_crypto_md5(data); }\n\
             export function sha1(data: bytes) -> bytes { return host_crypto_sha1(data); }\n\
             export function sha256(data: bytes) -> bytes { return host_crypto_sha256(data); }\n\
             export function hmac_sha256(key: bytes, data: bytes) -> bytes { return host_crypto_hmac_sha256(key, data); }\n\
             export function same(left: bytes, right: bytes) -> bool { return host_crypto_same(left, right); }\n\
             export function hash_password(password: string) -> string { return host_crypto_hash_password(password); }\n\
             export function check_password(password: string, stored: string) -> bool { return host_crypto_check_password(password, stored); }",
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
             export function chars(text: string) -> list<char> { return host_text_chars(text); }\n\
             export function from_chars(characters: list<char>) -> string { let mut text = \"\"; for (character in characters) text = text + \"{character}\"; return text; }\n\
             export function parse_i64(text: string) -> Option<i64> { let result = host_text_parse_i64(text); if (result[1]) return Some(result[0]); return None; }\n\
             export function parse_f64(text: string) -> Option<f64> { let result = host_text_parse_float(text); if (result[1]) return Some(result[0]); return None; }\n\
             export function from_bytes(data: bytes) -> Outcome<string, TextError> { let result = host_text_from_bytes(data); if (result[1]) return Outcome<string, TextError>::Pass(result[0]); return Outcome<string, TextError>::Fail(TextError { code: \"XEN-TEXT\", message: \"the bytes are not UTF-8 text\", help: \"check that the data is text, and that no character was cut off\" }); }",
        ),
        "bytes" => Some(
            "export function from_list(values: list<i32>) -> bytes { return host_bytes_from_list(values); }\n\
             export function slice(data: bytes, start: i32, end: i32) -> bytes { return host_bytes_slice(data, start, end); }\n\
             export function index_of(data: bytes, part: bytes) -> Option<i32> { let index = host_bytes_index_of(data, part, 0); if (index < 0) return None; return Some(index); }\n\
             export function index_of_from(data: bytes, part: bytes, start: i32) -> Option<i32> { let index = host_bytes_index_of(data, part, start); if (index < 0) return None; return Some(index); }\n\
             export function join(parts: list<bytes>) -> bytes { return host_bytes_join(parts); }\n\
             export function xor(data: bytes, key: bytes) -> bytes { return host_bytes_xor(data, key); }\n\
             export function to_be_bytes(value: i64, size: i32) -> bytes { return host_bytes_of_i64(value, size, false); }\n\
             export function to_le_bytes(value: i64, size: i32) -> bytes { return host_bytes_of_i64(value, size, true); }\n\
             export function from_be_bytes(data: bytes, start: i32, size: i32) -> i64 { return host_bytes_to_i64(data, start, size, false); }\n\
             export function from_le_bytes(data: bytes, start: i32, size: i32) -> i64 { return host_bytes_to_i64(data, start, size, true); }\n\
             export function f64_to_be_bytes(value: f64) -> bytes { return host_bytes_of_float(value, false); }\n\
             export function f64_to_le_bytes(value: f64) -> bytes { return host_bytes_of_float(value, true); }\n\
             export function f64_from_be_bytes(data: bytes, start: i32, size: i32) -> f64 { return host_bytes_to_float(data, start, size, false); }\n\
             export function f64_from_le_bytes(data: bytes, start: i32, size: i32) -> f64 { return host_bytes_to_float(data, start, size, true); }\n\
             export function to_base64(data: bytes) -> string { return host_bytes_to_base64(data, false); }\n\
             export function from_base64(text: string) -> Option<bytes> { let result: tuple<bytes, bool> = host_bytes_from_base64(text, false); if (!result[1]) return None; return Some(result[0]); }\n\
             export function to_base64url(data: bytes) -> string { return host_bytes_to_base64(data, true); }\n\
             export function from_base64url(text: string) -> Option<bytes> { let result: tuple<bytes, bool> = host_bytes_from_base64(text, true); if (!result[1]) return None; return Some(result[0]); }",
        ),
        "shared" => Some(
            "export function get(name: string) -> i64 { return host_shared_get(name); }\n\
             export function replace(name: string, expected: i64, value: i64, keep_ms: i64) -> bool { return host_shared_replace(name, expected, value, keep_ms); }\n\
             export function serial() -> i64 { return host_shared_serial(); }\n\
             export function publish(channel: string, data: bytes) -> null { return host_shared_publish(channel, data); }\n\
             export function position() -> i64 { return host_shared_position(); }\n\
             export function next(channel: string, position: i64) -> tuple<bytes, i64> { return host_shared_next(channel, position); }",
        ),
        "task" => Some(
            "export function spawn(work: fn() -> null) -> i64 { return host_task_spawn(work); }\n\
             export function wait(task: i64) -> null { return host_task_wait(task); }\n\
             export function wait_all() -> null { return host_task_wait_all(); }\n\
             export function pause() -> null { return host_task_pause(); }\n\
             export function wait_for_stop() -> null { return host_task_wait_for_stop(); }\n\
             export function workers(count: i32) -> i32 { return host_task_workers(count); }\n\
             export function processors() -> i32 { return host_task_processors(); }",
        ),
        "tls" => Some(
            "export struct TlsError { code: string, message: string, help: string }\n\
             grab { Outcome } from \"std::outcome\";\n\
             export function server(certificate: string, key: string) -> Outcome<i64, TlsError> { let result = host_tls_server(certificate, key); let problem = result[1]; if (len(problem) == 0) return Outcome<i64, TlsError>::Pass(result[0]); return Outcome<i64, TlsError>::Fail(TlsError { code: \"XEN-TLS\", message: problem, help: \"give the paths of a PEM certificate chain and its private key\" }); }\n\
             export function secure(server: i64, connection: i64) -> Outcome<null, TlsError> { let problem = host_tls_secure(server, connection); if (len(problem) == 0) return Outcome<null, TlsError>::Pass(null); return Outcome<null, TlsError>::Fail(TlsError { code: \"XEN-TLS\", message: problem, help: \"close the connection: the client may not use TLS, or not trust the certificate\" }); }\n\
             export function connect(address: string, host: string) -> Outcome<i64, TlsError> { let result = host_tls_connect(address, host, \"\"); let problem = result[1]; if (len(problem) == 0) return Outcome<i64, TlsError>::Pass(result[0]); return Outcome<i64, TlsError>::Fail(TlsError { code: \"XEN-TLS\", message: problem, help: \"check the host name, and that the server has a certificate for it\" }); }\n\
             export function connect_trusting(address: string, host: string, certificates: string) -> Outcome<i64, TlsError> { let result = host_tls_connect(address, host, certificates); let problem = result[1]; if (len(problem) == 0) return Outcome<i64, TlsError>::Pass(result[0]); return Outcome<i64, TlsError>::Fail(TlsError { code: \"XEN-TLS\", message: problem, help: \"check the host name, and that the file has the certificate that signed the server's\" }); }\n\
             function upgraded(problem: string) -> Outcome<null, TlsError> { if (len(problem) == 0) return Outcome<null, TlsError>::Pass(null); return Outcome<null, TlsError>::Fail(TlsError { code: \"XEN-TLS\", message: problem, help: \"check the host name, and which certificates are trusted\" }); }\n\
             export function upgrade(connection: i64, host: string) -> Outcome<null, TlsError> { return upgraded(host_tls_upgrade(connection, host, \"\", true)); }\n\
             export function upgrade_trusting(connection: i64, host: string, certificates: string) -> Outcome<null, TlsError> { return upgraded(host_tls_upgrade(connection, host, certificates, true)); }\n\
             export function upgrade_unchecked(connection: i64, host: string) -> Outcome<null, TlsError> { return upgraded(host_tls_upgrade(connection, host, \"\", false)); }",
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

    /// What a package offers to others.
    pub fn library_path(&self) -> PathBuf {
        self.root.join("src/lib.xen")
    }

    /// Whether this is a package for others to use, and not a program.
    pub fn is_package(&self) -> bool {
        !self.main_path.is_file() && self.library_path().is_file()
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
