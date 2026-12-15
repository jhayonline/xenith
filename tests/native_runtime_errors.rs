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
                "grab { pick } from \"helper\"\nfunction main() -> i32 {\n    let items: list<string> = [\"a\"]\n    echo(pick(items, 3))\n    return 0\n}\n",
            ),
            (
                "helper.xen",
                "export function pick(items: list<string>, index: i32) -> string {\n    return items[index]\n}\n",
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
        &[("main.xen", "function main() -> i32 {\n    panic(\"say \\\"hi\\\"\\nthen stop\")\n    return 0\n}\n")],
    );
    let output = Command::new(&executable).env("XENITH_MESSAGE_FORMAT", "json").output().unwrap();
    let record: serde_json::Value =
        serde_json::from_str(String::from_utf8_lossy(&output.stderr).trim_end()).unwrap();
    assert_eq!(record["message"], "say \"hi\"\nthen stop");
    assert_eq!(record["line"], 2);
}
