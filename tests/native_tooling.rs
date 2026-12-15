//! The command-line contract other programs rely on: exit codes, machine-readable
//! diagnostics, build records, versions and toolchain errors. OsXLand drives
//! `xenith` this way to build a user's config.

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

fn xenith(directory: &Path, arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_xenith"))
        .args(arguments)
        .current_dir(directory)
        .output()
        .unwrap()
}

fn project(directory: &Path, main: &str) -> PathBuf {
    let root = directory.join("app");
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("xenith.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2027\"\n",
    )
    .unwrap();
    fs::write(root.join("src/main.xen"), main).unwrap();
    root
}

#[test]
fn exit_codes_separate_program_errors_from_usage_and_toolchain_failures() {
    let directory = tempfile::tempdir().unwrap();
    let broken = project(directory.path(), "function main() -> i32 { return missing }\n");
    assert_eq!(xenith(&broken, &["check"]).status.code(), Some(1), "compile errors");
    assert_eq!(xenith(&broken, &["build"]).status.code(), Some(1), "compile errors");

    let outside = tempfile::tempdir().unwrap();
    assert_eq!(xenith(outside.path(), &["build"]).status.code(), Some(2), "no project");
    assert_eq!(xenith(outside.path(), &["frobnicate"]).status.code(), Some(2), "bad command");
}

#[test]
fn a_missing_c_compiler_is_one_clear_error() {
    let directory = tempfile::tempdir().unwrap();
    let root = project(directory.path(), "function main() -> i32 { return 0 }\n");
    let empty = tempfile::tempdir().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_xenith"))
        .arg("build")
        .current_dir(&root)
        .env("PATH", empty.path())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(3));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("no C compiler found"), "{stderr}");
    let install = if cfg!(target_os = "macos") { "xcode-select --install" } else { "build-essential" };
    assert!(stderr.contains(install), "{stderr}");
    assert!(!stderr.contains("not implemented"), "{stderr}");
}
