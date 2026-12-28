//! Library packages imported through `[dependencies]` in `xenith.toml`, built
//! with the real `xenith` binary, the way OsXLand builds a user's config: the
//! config project lives in one place and the library it imports in another.

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

/// Write a package: a `xenith.toml` with the given path dependencies, and
/// files under `src/`.
fn package(root: &Path, name: &str, dependencies: &[(&str, &str)], files: &[(&str, &str)]) -> PathBuf {
    fs::create_dir_all(root.join("src")).unwrap();
    let mut manifest = format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2028\"\n");
    if !dependencies.is_empty() {
        manifest.push_str("\n[dependencies]\n");
        for (dependency, path) in dependencies {
            manifest.push_str(&format!("{dependency} = {{ path = \"{path}\" }}\n"));
        }
    }
    fs::write(root.join("xenith.toml"), manifest).unwrap();
    for (file, source) in files {
        let path = root.join("src").join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, source).unwrap();
    }
    root.to_path_buf()
}

fn xenith(directory: &Path, arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_xenith"))
        .args(arguments)
        .current_dir(directory)
        .output()
        .unwrap()
}

/// Build the project and run what it built, returning the program's output.
fn build_and_run(project: &Path, name: &str) -> Output {
    let build = xenith(project, &["build"]);
    assert!(
        build.status.success(),
        "build failed: {}",
        String::from_utf8_lossy(&build.stderr)
    );
    Command::new(project.join("target/host/debug").join(name))
        .output()
        .unwrap()
}

const OSXLAND_LIB: &str = r#"
grab { modifier_label } from "keys";

export struct Bind { mods: string, key: string, action: string }

export function bind(mods: string, key: string, action: string) -> Bind {
    return Bind { mods: modifier_label(mods), key: key, action: action };
}

export function describe(entry: Bind) -> string {
    let mods: string = entry.mods;
    let key: string = entry.key;
    let action: string = entry.action;
    return "{mods}+{key} -> {action}";
}
"#;

const OSXLAND_KEYS: &str = r#"
export function modifier_label(mods: string) -> string {
    if (mods == "SUPER") { return "Cmd"; }
    return mods;
}
"#;

#[test]
fn a_config_imports_a_library_installed_outside_the_project() {
    let directory = tempfile::tempdir().unwrap();
    // Where OsXLand installs its module: the path has a space in it.
    let library = package(
        &directory.path().join("Application Support/OsXLand/xenith/osxland"),
        "osxland",
        &[],
        &[("lib.xen", OSXLAND_LIB), ("keys.xen", OSXLAND_KEYS)],
    );
    let config = package(
        &directory.path().join("config/osxland"),
        "config",
        &[("osxland", library.to_str().unwrap())],
        &[(
            "main.xen",
            r#"
grab { bind, describe, Bind } from "osxland";
grab { modifier_label } from "osxland/keys";

function main() -> i32 {
    let entry: Bind = bind("SUPER", "Q", "close");
    let line: string = describe(entry);
    echo(line);
    let label: string = modifier_label("SUPER");
    echo(label);
    return 0;
}
"#,
        )],
    );
    // The executable is named after the project folder, not the package.
    let output = build_and_run(&config, "osxland");
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "Cmd+Q -> close\nCmd\n");
}

#[test]
fn dependency_paths_are_relative_to_the_manifest_that_declares_them() {
    let directory = tempfile::tempdir().unwrap();
    package(&directory.path().join("osxland"), "osxland", &[], &[("lib.xen", OSXLAND_LIB), ("keys.xen", OSXLAND_KEYS)]);
    let config = package(
        &directory.path().join("config"),
        "config",
        &[("osxland", "../osxland")],
        &[(
            "main.xen",
            "grab { bind, describe } from \"osxland\";\nfunction main() -> i32 {\n    let line: string = describe(bind(\"ALT\", \"1\", \"workspace\"));\n    echo(line);\n    return 0;\n}\n",
        )],
    );
    let output = build_and_run(&config, "config");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "ALT+1 -> workspace\n");
}

#[test]
fn a_library_resolves_its_own_dependencies() {
    let directory = tempfile::tempdir().unwrap();
    package(
        &directory.path().join("base"),
        "base",
        &[],
        &[("lib.xen", "export function base_value() -> i32 { return 40; }\n")],
    );
    // middle names `base` in its own manifest; the config never mentions it.
    package(
        &directory.path().join("middle"),
        "middle",
        &[("base", "../base")],
        &[(
            "lib.xen",
            "grab { base_value } from \"base\";\nexport function answer() -> i32 { return base_value() + 2; }\n",
        )],
    );
    let config = package(
        &directory.path().join("config"),
        "config",
        &[("middle", "../middle")],
        &[(
            "main.xen",
            "grab { answer } from \"middle\";\nfunction main() -> i32 { return answer(); }\n",
        )],
    );
    assert_eq!(build_and_run(&config, "config").status.code(), Some(42));
}

#[test]
fn editing_a_dependency_rebuilds_the_config() {
    let directory = tempfile::tempdir().unwrap();
    let library = package(
        &directory.path().join("osxland"),
        "osxland",
        &[],
        &[("lib.xen", "export function gaps() -> i32 { return 4; }\n")],
    );
    let config = package(
        &directory.path().join("config"),
        "config",
        &[("osxland", "../osxland")],
        &[("main.xen", "grab { gaps } from \"osxland\";\nfunction main() -> i32 { return gaps(); }\n")],
    );
    assert_eq!(build_and_run(&config, "config").status.code(), Some(4));
    fs::write(library.join("src/lib.xen"), "export function gaps() -> i32 { return 8; }\n").unwrap();
    assert_eq!(build_and_run(&config, "config").status.code(), Some(8));
}

fn build_error(config: &Path) -> String {
    let output = xenith(config, &["build"]);
    assert!(!output.status.success());
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn an_undeclared_library_import_says_where_it_looked() {
    let directory = tempfile::tempdir().unwrap();
    let config = package(
        &directory.path().join("config"),
        "config",
        &[],
        &[("main.xen", "grab { gaps } from \"osxland\";\nfunction main() -> i32 { return gaps(); }\n")],
    );
    let error = build_error(&config);
    assert!(error.contains("cannot find imported module `osxland`"), "{error}");
    assert!(error.contains("no dependency `osxland`"), "{error}");
}

#[test]
fn a_dependency_that_is_not_a_package_is_reported() {
    let directory = tempfile::tempdir().unwrap();
    fs::create_dir_all(directory.path().join("empty")).unwrap();
    let config = package(
        &directory.path().join("config"),
        "config",
        &[("osxland", "../empty")],
        &[("main.xen", "grab { gaps } from \"osxland\";\nfunction main() -> i32 { return gaps(); }\n")],
    );
    let error = build_error(&config);
    assert!(error.contains("is not a Xenith package"), "{error}");
}

#[test]
fn a_dependency_shadowed_by_a_local_file_is_an_error() {
    let directory = tempfile::tempdir().unwrap();
    package(
        &directory.path().join("osxland"),
        "osxland",
        &[],
        &[("lib.xen", "export function gaps() -> i32 { return 4; }\n")],
    );
    let config = package(
        &directory.path().join("config"),
        "config",
        &[("osxland", "../osxland")],
        &[
            ("main.xen", "grab { gaps } from \"osxland\";\nfunction main() -> i32 { return gaps(); }\n"),
            ("osxland.xen", "export function gaps() -> i32 { return 1; }\n"),
        ],
    );
    let error = build_error(&config);
    assert!(error.contains("names both the dependency `osxland`"), "{error}");
}

#[test]
fn relative_imports_inside_a_project_still_work() {
    let directory = tempfile::tempdir().unwrap();
    let config = package(
        &directory.path().join("config"),
        "config",
        &[],
        &[
            ("main.xen", "grab { gaps } from \"settings/general\";\nfunction main() -> i32 { return gaps(); }\n"),
            ("settings/general.xen", "export function gaps() -> i32 { return 6; }\n"),
        ],
    );
    assert_eq!(build_and_run(&config, "config").status.code(), Some(6));
}

#[test]
fn importing_a_declaration_the_library_also_imports_is_not_a_duplicate() {
    // main imports `label` from keys, and from lib, which imports it from
    // keys too. Both paths lead to one declaration.
    let directory = tempfile::tempdir().unwrap();
    let config = package(
        &directory.path().join("config"),
        "config",
        &[],
        &[
            ("keys.xen", "export struct Key { code: i32 }\nexport function label() -> i32 { return 1; }\n"),
            (
                "lib.xen",
                "grab { label, Key } from \"keys\";\nexport function wrapped() -> i32 { let key: Key = Key { code: 40 }; return label() + key.code; }\n",
            ),
            (
                "main.xen",
                "grab { wrapped } from \"lib\";\ngrab { label, Key } from \"keys\";\nfunction main() -> i32 { let key: Key = Key { code: 1 }; return wrapped() + label() - key.code; }\n",
            ),
        ],
    );
    assert_eq!(build_and_run(&config, "config").status.code(), Some(41));
}

#[test]
fn two_modules_can_export_functions_of_one_name() {
    let directory = tempfile::tempdir().unwrap();
    let config = package(
        &directory.path().join("config"),
        "config",
        &[],
        &[
            ("a.xen", "export function value() -> i32 { return 1; }\n"),
            ("b.xen", "grab { value } from \"a\";\nexport function other() -> i32 { return value(); }\n"),
            ("c.xen", "export function value() -> i32 { return 2; }\n"),
            ("main.xen", "grab { other } from \"b\";\ngrab { value } from \"c\";\nfunction main() -> i32 { return other() + value(); }\n"),
        ],
    );
    assert_eq!(build_and_run(&config, "config").status.code(), Some(3));
}

#[test]
fn a_namespaced_call_inside_an_interpolation_is_resolved() {
    let directory = tempfile::tempdir().unwrap();
    let config = package(
        &directory.path().join("config"),
        "config",
        &[],
        &[
            ("keys.xen", "export function label() -> string { return \"Cmd\"; }\n"),
            (
                "main.xen",
                "grab * as keys from \"keys\";\nfunction main() -> i32 {\n    echo(\"{keys.label()}+Q\");\n    return 0;\n}\n",
            ),
        ],
    );
    let output = build_and_run(&config, "config");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "Cmd+Q\n");
}

#[test]
fn library_struct_defaults_work_through_named_and_namespaced_imports() {
    let directory = tempfile::tempdir().unwrap();
    package(
        &directory.path().join("osxland"),
        "osxland",
        &[],
        &[(
            "lib.xen",
            "export enum Dir { Left, Right }\nexport struct Notch { side: Dir = Dir::Right, gaps: i64 = 6 }\nexport function gaps(notch: Notch) -> i64 { return notch.gaps; }\n",
        )],
    );
    let config = package(
        &directory.path().join("config"),
        "config",
        &[("osxland", "../osxland")],
        &[(
            "main.xen",
            r#"grab { Notch, gaps } from "osxland";
grab * as osx from "osxland";
function main() -> i32 {
    let named: Notch = Notch {};
    let spaced = osx.Notch { gaps: 2 };
    echo("{gaps(named)} {spaced.gaps}");
    return 0;
}
"#,
        )],
    );
    let output = build_and_run(&config, "config");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "6 2\n");
}

#[test]
fn a_module_can_pass_its_functions_as_values() {
    let directory = tempfile::tempdir().unwrap();
    let module = r#"
const LIMIT: i32 = 5;

function index(n: i32) -> i32 { return n + LIMIT; }
export function shown(n: i32) -> i32 { return n * 2; }

export function apply(work: fn(i32) -> i32, n: i32) -> i32 { return work(n); }

export function routes() -> list<fn(i32) -> i32> {
    let first = index;
    return [first, index, shown];
}

export function total() -> i32 {
    return apply(index, 1) + apply(shown, 1);
}

export function hidden(index: i32) -> i32 { return index; }
"#;
    let project = package(
        &directory.path().join("values"),
        "values",
        &[],
        &[
            (
                "main.xen",
                r#"
grab { routes, total, hidden } from "module";
grab * as other from "module";

function index(n: i32) -> i32 { return n - 100; }

function main() -> i32 {
    for (work in routes()) echo("{work(10)}");
    echo("{total()} {hidden(3)} {index(0)}");
    echo("{other.total()}");
    return 0;
}
"#,
            ),
            ("module.xen", module),
        ],
    );
    let output = build_and_run(&project, "values");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "15\n15\n20\n8 3 -100\n8\n"
    );
}

/// The packages of a project lie next to each other, and one uses another.
#[test]
fn a_dependency_with_a_version_is_a_package_that_ace_fetched() {
    let directory = tempfile::tempdir().unwrap();
    let project = directory.path().join("shop");
    let main = "grab { title } from \"page\";\nfunction main() -> i32 { echo(title(\"shop\")); return 0; }\n";
    let manifest = |name: &str, dependencies: &str| {
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2028\"\n\n[dependencies]\n{dependencies}\n")
    };
    package(&project, "shop", &[], &[("main.xen", main)]);
    fs::write(project.join("xenith.toml"), manifest("shop", "page = \"1.0\"")).unwrap();

    let missing = xenith(&project, &["check"]);
    let missing = String::from_utf8_lossy(&missing.stderr);
    assert!(missing.contains("the package `page` isn't here yet: run `ace build`"), "{missing}");

    let packages = project.join(".ace/packages");
    let page = "grab { loud } from \"words\";\nexport function title(name: string) -> string { return loud(name); }\n";
    package(&packages.join("page"), "page", &[], &[("lib.xen", page)]);
    let words = "{ git = \"https://example.com/words\", version = \"2.1\" }";
    fs::write(packages.join("page/xenith.toml"), manifest("page", &format!("words = {words}"))).unwrap();
    let words = "export function loud(text: string) -> string { return text + \"!\"; }\n";
    package(&packages.join("words"), "words", &[], &[("lib.xen", words)]);

    let output = build_and_run(&project, "shop");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "shop!\n");
}

/// A package from a folder was built by itself before, so it has fetched packages too.
#[test]
fn a_program_has_one_copy_of_a_fetched_package() {
    let directory = tempfile::tempdir().unwrap();
    let project = directory.path().join("shop");
    let web = directory.path().join("web");
    let manifest = |name: &str, dependencies: &str| {
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2028\"\n\n[dependencies]\n{dependencies}\n")
    };
    let store = |place: &str| format!("export struct Store {{\n    name: string\n}}\n\nexport function place() -> string {{ return \"{place}\"; }}\n");
    let page = "grab { Store, place } from \"store\";\nexport function show(store: Store) -> string { return store.name + \" from \" + place(); }\n";
    let main = "grab { Store } from \"store\";\ngrab { show } from \"web\";\nfunction main() -> i32 { echo(show(Store { name: \"kente\" })); return 0; }\n";

    package(&web, "web", &[], &[("lib.xen", page)]);
    fs::write(web.join("xenith.toml"), manifest("web", "store = \"1.0\"")).unwrap();
    package(&web.join(".ace/packages/store"), "store", &[], &[("lib.xen", &store("web"))]);
    package(&project, "shop", &[], &[("main.xen", main)]);
    fs::write(project.join("xenith.toml"), manifest("shop", "web = { path = \"../web\" }\nstore = \"1.0\"")).unwrap();
    package(&project.join(".ace/packages/store"), "store", &[], &[("lib.xen", &store("shop"))]);

    let output = build_and_run(&project, "shop");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "kente from shop\n");

    // By itself, it still uses its own.
    let checked = xenith(&web, &["check"]);
    assert!(checked.status.success(), "{}", String::from_utf8_lossy(&checked.stderr));
}

#[test]
fn a_dependency_needs_a_version_or_a_path() {
    let directory = tempfile::tempdir().unwrap();
    package(directory.path(), "shop", &[], &[("main.xen", "grab { a } from \"page\";\nfunction main() -> i32 { return 0; }\n")]);
    let manifest = fs::read_to_string(directory.path().join("xenith.toml")).unwrap();
    fs::write(directory.path().join("xenith.toml"), manifest + "\n[dependencies]\npage = 1\n").unwrap();
    let output = xenith(directory.path(), &["check"]);
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("dependency `page`") && error.contains("needs a version or a path"), "{error}");
}

#[test]
fn a_program_can_become_another_one() {
    let directory = tempfile::tempdir().unwrap();
    let main = r#"
grab { become } from "std::process";

function main() -> i32 {
    echo("before");
    let failed = become("no-such-program-here", ["now"]);
    echo(failed.code);

    become("sh", ["-c", "echo \"$1\"; exit 7", "sh", "two words"]);
    echo("never");
    return 0;
}
"#;
    package(&directory.path().join("app"), "app", &[], &[("main.xen", main)]);
    let output = build_and_run(&directory.path().join("app"), "app");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "before\nXEN-PROCESS\ntwo words\n");
    assert_eq!(output.status.code(), Some(7));
}

#[test]
fn a_package_without_a_program_can_be_checked() {
    let directory = tempfile::tempdir().unwrap();
    let source = "export function first<T>(items: list<T>) -> T { return items[0]; }\n";
    let library = package(directory.path(), "tools", &[], &[("lib.xen", source)]);
    let checked = xenith(&library, &["check"]);
    assert!(checked.status.success(), "{}", String::from_utf8_lossy(&checked.stderr));

    let wrong = "grab { half } from \"numbers\";\nexport function none() -> i32 { return half(\"text\"); }\n";
    let numbers = "export function half(number: i32) -> i32 { return number / 2; }\n";
    let library = package(directory.path(), "tools", &[], &[("lib.xen", wrong), ("numbers.xen", numbers)]);
    let checked = xenith(&library, &["check"]);
    let message = String::from_utf8_lossy(&checked.stderr).into_owned();
    assert!(!checked.status.success());
    assert!(message.contains("lib.xen:2:") && !message.contains("exactly one main"), "{message}");
}
