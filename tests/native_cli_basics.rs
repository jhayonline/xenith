use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

fn compile(source: &str, directory: &Path, name: &str) -> PathBuf {
    let main = directory.join(format!("{name}.xen"));
    fs::write(&main, source).unwrap();
    let (program, _) = xenith::native::project::load_program(&main).unwrap();
    let typed = xenith::native::check::check(&program).unwrap();
    let object = directory.join(format!("{name}.o"));
    let executable = directory.join(name);
    xenith::native::codegen::emit_object(&typed, &object).unwrap();
    xenith::native::codegen::link_host(&object, &executable).unwrap();
    executable
}

#[test]
fn cli_parses_flags_options_duplicates_and_end_of_options() {
    let dir = tempfile::tempdir().unwrap();
    let source = r#"
grab { args } from "std::env"
grab { parse, has_flag, option } from "std::cli"
function main() -> i32 {
    let parsed = parse(args())
    if (len(parsed[3]) != 0) { return 1 }
    if (!has_flag(parsed[2], "verbose")) { return 2 }
    if (!has_flag(parsed[2], "a") || !has_flag(parsed[2], "b") || !has_flag(parsed[2], "c")) { return 3 }
    if (option(parsed[1], "output", "") != "new name.txt") { return 4 }
    if (option(parsed[1], "n", "") != "7") { return 5 }
    if (option(parsed[1], "missing", "fallback") != "fallback") { return 6 }
    if (option(parsed[1], "empty", "fallback") != "") { return 7 }
    if (len(parsed[0]) != 3 || parsed[0][0] != "input file.txt" || parsed[0][1] != "--literal" || parsed[0][2] != "") { return 8 }
    return 0
}
"#;
    let executable = compile(source, dir.path(), "parse");
    let output = Command::new(executable)
        .args([
            "--verbose",
            "--output=old.txt",
            "--output",
            "new name.txt",
            "-n",
            "7",
            "-abc",
            "--empty=",
            "input file.txt",
            "--",
            "--literal",
            "",
        ])
        .output()
        .unwrap();
    assert_eq!(
        output.status.code(),
        Some(0),
        "stdout: {} stderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn cli_reports_malformed_options_without_crashing() {
    let dir = tempfile::tempdir().unwrap();
    let source = r#"
grab { args } from "std::env"
grab { parse } from "std::cli"
function main() -> i32 {
    let parsed = parse(args())
    if (len(parsed[3]) == 0) { return 1 }
    return 0
}
"#;
    let executable = compile(source, dir.path(), "invalid_option");
    assert_eq!(
        Command::new(executable)
            .args(["--=invalid"])
            .status()
            .unwrap()
            .code(),
        Some(0)
    );
}

#[test]
fn standard_io_reads_stdin_and_writes_stdout_and_stderr() {
    let dir = tempfile::tempdir().unwrap();
    let source = r#"
grab { read_stdin, write_stdout_line, write_stderr_line } from "std::io"
function main() -> i32 {
    let input = read_stdin()
    if (len(input[1]) != 0 || input[0] != "payload") { return 1 }
    if (len(write_stdout_line("out")) != 0) { return 2 }
    if (len(write_stderr_line("err")) != 0) { return 3 }
    return 0
}
"#;
    let executable = compile(source, dir.path(), "stdio");
    let mut child = Command::new(executable)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"payload").unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(output.stdout, b"out\n");
    assert_eq!(output.stderr, b"err\n");
}

#[test]
fn subprocess_capture_drains_both_streams_and_preserves_arguments() {
    let dir = tempfile::tempdir().unwrap();
    let child_source = r#"
grab { args } from "std::env"
grab { write_stdout_line, write_stderr } from "std::io"
function main() -> i32 {
    let arguments = args()
    let mut i: i32 = 0
    while (i < 12000) {
        write_stderr("123456789\n")
        i = i + 1
    }
    write_stdout_line(arguments[1])
    return 7
}
"#;
    let child = compile(child_source, dir.path(), "child");
    let parent_source = format!(
        r#"
grab {{ run }} from "std::process"
function main() -> i32 {{
    let no_args: list<string> = []
    let arguments: list<string> = ["one argument; still one"]
    let child = run("{}", arguments)
    if (len(child[3]) != 0) {{ return 1 }}
    if (child[0] != 7) {{ return 2 }}
    if (child[1] != "one argument; still one\n") {{ return 3 }}
    if (len(child[2]) != 120000) {{ return 4 }}
    let missing = run("/definitely/not/a/xenith-command", no_args)
    if (len(missing[3]) == 0 || missing[0] != -1) {{ return 5 }}
    return 0
}}
"#,
        child.display()
    );
    let parent = compile(&parent_source, dir.path(), "parent");
    let output = Command::new(parent).output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(0),
        "stdout: {} stderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
