//! With XENITH_MESSAGE_FORMAT=json, a program that fails at run time reports
//! the error on stderr as one JSON diagnostic, as the compiler does.

use std::{fs, path::Path, process::Command};

fn build(root: &Path, files: &[(&str, &str)]) -> std::path::PathBuf {
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("xenith.toml"), "[package]\nname = \"app\"\nedition = \"2027\"\n").unwrap();
    for (name, source) in files {
        fs::write(root.join("src").join(name), source).unwrap();
    }
    let build = Command::new(env!("CARGO_BIN_EXE_xenith"))
        .arg("build")
        .current_dir(root)
        .output()
        .unwrap();
    assert!(build.status.success(), "{}", String::from_utf8_lossy(&build.stderr));
    root.join("target/host/debug").join(root.file_name().unwrap())
}

#[test]
fn a_runtime_error_is_one_json_diagnostic_naming_its_file_and_line() {
    let directory = tempfile::tempdir().unwrap();
    let executable = build(
        &directory.path().join("app"),
        &[
            (
                "main.xen",
                "grab { pick } from \"helper\";\nfunction main() -> i32 {\n    let items: list<string> = [\"a\"];\n    echo(pick(items, 3));\n    return 0;\n}\n",
            ),
            (
                "helper.xen",
                "export function pick(items: list<string>, index: i32) -> string {\n    return items[index];\n}\n",
            ),
        ],
    );
    let output = Command::new(&executable).env("XENITH_MESSAGE_FORMAT", "json").output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let record: serde_json::Value =
        serde_json::from_str(String::from_utf8_lossy(&output.stderr).trim_end()).unwrap();
    assert_eq!(record["type"], "diagnostic");
    assert_eq!(record["phase"], "runtime");
    assert_eq!(record["code"], "XEN004");
    assert_eq!(record["message"], "index out of bounds");
    assert!(record["file"].as_str().unwrap().ends_with("src/helper.xen"), "{record}");
    assert_eq!(record["line"], 2);
    assert_eq!(record["function"], "pick");

    // Without the variable, the human-readable report is unchanged.
    let output = Command::new(&executable).output().unwrap();
    assert!(String::from_utf8_lossy(&output.stderr).starts_with("Xenith error XEN004"));
}

#[test]
fn a_panic_message_is_escaped_in_the_json_report() {
    let directory = tempfile::tempdir().unwrap();
    let executable = build(
        &directory.path().join("app"),
        &[("main.xen", "function main() -> i32 {\n    panic(\"say \\\"hi\\\"\\nthen stop\");\n    return 0;\n}\n")],
    );
    let output = Command::new(&executable).env("XENITH_MESSAGE_FORMAT", "json").output().unwrap();
    let record: serde_json::Value =
        serde_json::from_str(String::from_utf8_lossy(&output.stderr).trim_end()).unwrap();
    assert_eq!(record["message"], "say \"hi\"\nthen stop");
    assert_eq!(record["line"], 2);
}

#[test]
fn a_caught_error_names_the_function_and_line_that_raised_it() {
    // Each error follows a call that returned, whose function and lines must not
    // be blamed.
    let source = r#"function add(a: i32, b: i32) -> i32 {
    return a + b;
}
function pick(items: list<i32>, at: i32) -> i32 {
    let sum = add(1, 2);
    return items[at + sum];
}
function attempt(which: i32) -> null {
    let mut items: list<i32> = [10, 20, 30];
    let zero = 0;
    let big = 2147483647;
    try {
        if (which == 0) { echo("{pick(items, 5)}"); }
        if (which == 1) { echo("{add(1, 2) / zero}"); }
        if (which == 2) { echo("{add(big, 1)}"); }
        if (which == 3) { echo("{big + add(1, 1)}"); }
        if (which == 4) { items[add(5, 5)] = 1; }
        if (which == 5) { panic("stop {add(3, 4)}"); }
    } catch (error) {
        echo("{error.function}:{error.line} {error.message}");
    }
    return null;
}
function main() -> i32 {
    for (which in range(0, 6)) { attempt(which); }
    return 0;
}
"#;
    let directory = tempfile::tempdir().unwrap();
    let executable = build(&directory.path().join("app"), &[("main.xen", source)]);
    let output = Command::new(&executable).output().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "pick:6 index out of bounds\n\
         attempt:14 cannot divide by zero\n\
         add:2 integer overflow\n\
         attempt:16 integer overflow\n\
         attempt:17 index out of bounds\n\
         attempt:18 stop 7\n"
    );
}

#[test]
fn a_condition_that_fails_does_not_choose_a_branch() {
    let source = r#"function main() -> i32 {
    let big = 2147483647;
    let mut turns = 0;
    try {
        while (big + 1 <= 0) { turns = turns + 1; }
    } catch (error) {
        echo("{turns} {error.message}");
    }
    let low = -2147483647 - 1;
    try { echo("{low / -1}"); } catch (error) { echo(error.message); }
    return 0;
}
"#;
    let directory = tempfile::tempdir().unwrap();
    let executable = build(&directory.path().join("app"), &[("main.xen", source)]);
    let output = Command::new(&executable).output().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "0 integer overflow\ninteger overflow\n"
    );
}
