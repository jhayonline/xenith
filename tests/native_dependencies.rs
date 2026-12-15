//! Module imports built with the real `xenith` binary, the way OsXLand builds
//! a user's config.

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

/// Write a package: a `xenith.toml` with the given path dependencies, and
/// files under `src/`.
fn package(root: &Path, name: &str, dependencies: &[(&str, &str)], files: &[(&str, &str)]) -> PathBuf {
    fs::create_dir_all(root.join("src")).unwrap();
    let mut manifest = format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2027\"\n");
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

fn build_error(config: &Path) -> String {
    let output = xenith(config, &["build"]);
    assert!(!output.status.success());
    String::from_utf8_lossy(&output.stderr).into_owned()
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
            ("keys.xen", "export struct Key { code: i32 }\nexport function label() -> i32 { return 1 }\n"),
            (
                "lib.xen",
                "grab { label, Key } from \"keys\"\nexport function wrapped() -> i32 { let key: Key = Key { code: 40 } return label() + key.code }\n",
            ),
            (
                "main.xen",
                "grab { wrapped } from \"lib\"\ngrab { label, Key } from \"keys\"\nfunction main() -> i32 { let key: Key = Key { code: 1 } return wrapped() + label() - key.code }\n",
            ),
        ],
    );
    assert_eq!(build_and_run(&config, "config").status.code(), Some(41));
}

#[test]
fn two_different_functions_under_one_name_are_still_duplicates() {
    let directory = tempfile::tempdir().unwrap();
    let config = package(
        &directory.path().join("config"),
        "config",
        &[],
        &[
            ("a.xen", "export function value() -> i32 { return 1 }\n"),
            ("b.xen", "grab { value } from \"a\"\nexport function other() -> i32 { return value() }\n"),
            ("c.xen", "export function value() -> i32 { return 2 }\n"),
            ("main.xen", "grab { other } from \"b\"\ngrab { value } from \"c\"\nfunction main() -> i32 { return other() + value() }\n"),
        ],
    );
    let error = build_error(&config);
    assert!(error.contains("duplicate function `value`"), "{error}");
}
