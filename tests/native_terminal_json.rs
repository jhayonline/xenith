//! JSON gets a line for each part when a terminal shows it, and stays as it is in files and
//! for other programs.

use std::{fs, path::Path, process::{Command, Stdio}};

const PROGRAM: &str = r#"
grab { write_stdout_line } from "std::io";

struct User {
    name: string,
    tags: list<string> = []
}

function main() -> i32 {
    let body = serialize(User { name: "a \"[x], {{y}}\"", tags: ["b", "c"] });

    echo(body);
    echo("POST /users " + body + " 200 OK");
    echo(serialize([User { name: "d" }]));
    echo("[info] [1, 2] {{}} [{{broken {{\"a\":");
    let written = write_stdout_line(body);
    return 0;
}
"#;

const USER: &str = "{\n  \"name\": \"a \\\"[x], {y}\\\"\",\n  \"tags\": [\n    \"b\",\n    \"c\"\n  ]\n}";

fn build(root: &Path) -> String {
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("xenith.toml"), "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2028\"\n").unwrap();
    fs::write(root.join("src/main.xen"), PROGRAM).unwrap();
    let built = Command::new(env!("CARGO_BIN_EXE_xenith")).arg("build").current_dir(root).output().unwrap();
    assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
    let name = root.file_name().unwrap().to_str().unwrap();
    root.join("target/host/debug").join(name).to_str().unwrap().to_owned()
}

/// What the program prints when a terminal shows it. `script` makes one.
fn in_a_terminal(program: &str) -> String {
    let mut command = Command::new("script");
    if cfg!(target_os = "macos") {
        command.args(["-q", "/dev/null", program]);
    } else {
        command.args(["-qec", program, "/dev/null"]);
    }
    let output = command.stdin(Stdio::null()).output().unwrap();
    String::from_utf8(output.stdout).unwrap().replace('\r', "")
}

#[test]
fn json_has_lines_in_a_terminal_only() {
    let directory = tempfile::tempdir().unwrap();
    let program = build(&directory.path().join("app"));

    let shown = in_a_terminal(&program);
    let expected = format!(
        "{USER}\nPOST /users {USER} 200 OK\n[\n  {{\n    \"name\": \"d\",\n    \"tags\": []\n  }}\n]\n[info] [1, 2] {{}} [{{broken {{\"a\":\n{USER}\n"
    );
    assert!(shown.ends_with(&expected), "{shown}");

    let output = Command::new(&program).output().unwrap();
    let body = r#"{"name":"a \"[x], {y}\"","tags":["b","c"]}"#;
    let expected = format!(
        "{body}\nPOST /users {body} 200 OK\n[{{\"name\":\"d\",\"tags\":[]}}]\n[info] [1, 2] {{}} [{{broken {{\"a\":\n{body}\n"
    );
    assert_eq!(String::from_utf8(output.stdout).unwrap(), expected);
}
