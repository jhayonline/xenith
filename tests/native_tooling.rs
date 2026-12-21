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
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2028\"\n",
    )
    .unwrap();
    fs::write(root.join("src/main.xen"), main).unwrap();
    root
}

#[test]
fn exit_codes_separate_program_errors_from_usage_and_toolchain_failures() {
    let directory = tempfile::tempdir().unwrap();
    let broken = project(directory.path(), "function main() -> i32 { return missing; }\n");
    assert_eq!(xenith(&broken, &["check"]).status.code(), Some(1), "compile errors");
    assert_eq!(xenith(&broken, &["build"]).status.code(), Some(1), "compile errors");

    let outside = tempfile::tempdir().unwrap();
    assert_eq!(xenith(outside.path(), &["build"]).status.code(), Some(2), "no project");
    assert_eq!(xenith(outside.path(), &["frobnicate"]).status.code(), Some(2), "bad command");
}

#[test]
fn a_missing_c_compiler_is_one_clear_error() {
    let directory = tempfile::tempdir().unwrap();
    let root = project(directory.path(), "function main() -> i32 { return 0; }\n");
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

/// Every stdout line of a `--message-format json` command, parsed.
fn json_lines(output: &Output) -> Vec<serde_json::Value> {
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|line| serde_json::from_str(line).unwrap_or_else(|error| panic!("{error}: {line}")))
        .collect()
}

#[test]
fn diagnostics_come_out_as_json_records() {
    let directory = tempfile::tempdir().unwrap();
    let root = project(
        directory.path(),
        "function main() -> i32 {\n    let value: i32 = lenght(\"abc\");\n    return value;\n}\n",
    );
    for command in ["check", "build"] {
        let output = xenith(&root, &[command, "--message-format", "json"]);
        assert_eq!(output.status.code(), Some(1));
        let records = json_lines(&output);
        let diagnostic = &records[0];
        assert_eq!(diagnostic["type"], "diagnostic");
        assert_eq!(diagnostic["severity"], "error");
        assert_eq!(diagnostic["code"], "XEN1001");
        assert_eq!(diagnostic["message"], "unknown function `lenght`");
        assert!(diagnostic["file"].as_str().unwrap().ends_with("src/main.xen"));
        assert_eq!((diagnostic["line"].as_u64(), diagnostic["column"].as_u64()), (Some(2), Some(22)));
        assert_eq!((diagnostic["end_line"].as_u64(), diagnostic["end_column"].as_u64()), (Some(2), Some(28)));
        assert!(diagnostic["note"].is_string() && diagnostic["help"].is_string());
        assert_eq!(records.last().unwrap()["type"], command);
        assert_eq!(records.last().unwrap()["success"], false);
    }
}

#[test]
fn a_successful_build_reports_its_executable() {
    let directory = tempfile::tempdir().unwrap();
    let root = project(directory.path(), "function main() -> i32 {\n    echo(\"only this\");\n    return 0;\n}\n");
    let first = json_lines(&xenith(&root, &["build", "--message-format", "json"]));
    assert_eq!(first.len(), 1);
    assert_eq!(first[0]["type"], "build");
    assert_eq!(first[0]["success"], true);
    assert_eq!(first[0]["fresh"], false);
    let executable = PathBuf::from(first[0]["executable"].as_str().unwrap());
    assert_eq!(executable, root.join("target/host/debug/app").canonicalize().unwrap_or(root.join("target/host/debug/app")));
    let run = Command::new(&executable).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&run.stdout), "only this\n", "the program's stdout is its own");

    let again = json_lines(&xenith(&root, &["build", "--message-format", "json"]));
    assert_eq!(again[0]["fresh"], true);
}

#[test]
fn other_failures_come_out_as_one_error_record() {
    let directory = tempfile::tempdir().unwrap();
    let root = project(directory.path(), "function main() -> i32 { return 0; }\n");
    let empty = tempfile::tempdir().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_xenith"))
        .args(["build", "--message-format", "json"])
        .current_dir(&root)
        .env("PATH", empty.path())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(3));
    let records = json_lines(&output);
    assert_eq!(records[0]["type"], "error");
    assert_eq!(records[0]["kind"], "toolchain");
    assert!(records[0]["message"].as_str().unwrap().contains("no C compiler found"));
    assert_eq!(records[1], serde_json::json!({"type": "build", "success": false}));

    let outside = tempfile::tempdir().unwrap();
    let records = json_lines(&xenith(outside.path(), &["check", "--message-format", "json"]));
    assert_eq!(records[0]["kind"], "usage");
}

#[test]
fn version_names_the_compiler_and_its_edition() {
    let directory = tempfile::tempdir().unwrap();
    for flag in ["--version", "-V"] {
        let output = xenith(directory.path(), &[flag]);
        assert!(output.status.success());
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            format!("xenith {} (edition 2028)\n", env!("CARGO_PKG_VERSION"))
        );
    }
}

#[test]
fn a_project_for_a_newer_edition_is_refused_clearly() {
    let directory = tempfile::tempdir().unwrap();
    let root = project(directory.path(), "function main() -> i32 { return 0; }\n");
    fs::write(
        root.join("xenith.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2031\"\n",
    )
    .unwrap();
    let output = xenith(&root, &["build"]);
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("edition 2031") && stderr.contains("supports editions up to 2028"), "{stderr}");

    fs::write(root.join("xenith.toml"), "[package]\nname = \"app\"\nedition = \"latest\"\n").unwrap();
    let stderr = String::from_utf8_lossy(&xenith(&root, &["check"]).stderr).into_owned();
    assert!(stderr.contains("must be a year"), "{stderr}");

    // No edition, and an older one, are both fine.
    fs::write(root.join("xenith.toml"), "[package]\nname = \"app\"\n").unwrap();
    assert!(xenith(&root, &["check"]).status.success());
    fs::write(root.join("xenith.toml"), "[package]\nname = \"app\"\nedition = \"2024\"\n").unwrap();
    assert!(xenith(&root, &["check"]).status.success());
}

#[test]
fn doctor_proves_the_toolchain_by_building_a_program() {
    let directory = tempfile::tempdir().unwrap();
    let output = xenith(directory.path(), &["doctor"]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{stdout}");
    assert!(stdout.contains("ok   cc"), "{stdout}");
    assert!(stdout.contains("ok   build  compiled, linked and ran a test program"), "{stdout}");
}

#[test]
fn doctor_says_how_to_install_a_missing_c_compiler() {
    let directory = tempfile::tempdir().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_xenith"))
        .arg("doctor")
        .current_dir(directory.path())
        .env("PATH", directory.path())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(3));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("FAIL cc") && stdout.contains("no C compiler found"), "{stdout}");
}

#[test]
fn an_unknown_name_inside_an_expression_is_reported_at_the_name() {
    let directory = tempfile::tempdir().unwrap();
    let root = project(
        directory.path(),
        "function main() -> i32 {\n    let count: i32 = 1;\n    let total: i32 = count + missing;\n    return total;\n}\n",
    );
    let records = json_lines(&xenith(&root, &["check", "--message-format", "json"]));
    let diagnostic = &records[0];
    assert_eq!(diagnostic["message"], "unknown name `missing`");
    // `missing` starts at column 30 of line 3 and is 7 characters long.
    assert_eq!((diagnostic["line"].as_u64(), diagnostic["column"].as_u64()), (Some(3), Some(30)));
    assert_eq!(diagnostic["end_column"].as_u64(), Some(37));
}

#[test]
fn changing_a_fixed_name_is_reported_where_it_changes() {
    let directory = tempfile::tempdir().unwrap();
    // The comment mentions `next` first, and the `let` second: neither is the mistake.
    let root = project(
        directory.path(),
        "# Takes the next one.\nfunction main() -> i32 {\n    let next = 1;\n\n    if (next == 1) next = 2;\n\n    return next;\n}\n",
    );
    let records = json_lines(&xenith(&root, &["check", "--message-format", "json"]));
    let diagnostic = &records[0];
    assert_eq!(diagnostic["message"], "immutable binding `next`");
    assert_eq!((diagnostic["line"].as_u64(), diagnostic["column"].as_u64()), (Some(5), Some(20)));
    assert_eq!(diagnostic["end_column"].as_u64(), Some(24));
}

#[test]
fn a_guessed_position_is_never_in_a_comment() {
    let directory = tempfile::tempdir().unwrap();
    let root = project(
        directory.path(),
        "# The items are fixed.\nfunction main() -> i32 {\n    let items = [1, 2];\n\n    items[0] = 3;\n\n    return items[0];\n}\n",
    );
    let records = json_lines(&xenith(&root, &["check", "--message-format", "json"]));
    let diagnostic = &records[0];
    assert_eq!(diagnostic["message"], "immutable binding `items`");
    assert_ne!(diagnostic["line"].as_u64(), Some(1), "{diagnostic}");
}
