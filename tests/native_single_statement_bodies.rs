//! `if`, `else`, `while` and `for` take one statement as their body without braces.

use std::{fs, path::Path, process::Command};

use xenith::native::syntax::{parse, LET_AS_BODY, MISSING_SEMICOLON};

/// Build and run a program, returning what it printed.
fn run(source: &str) -> String {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir_all(root.path().join("src")).unwrap();
    fs::write(
        root.path().join("xenith.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2028\"\n",
    )
    .unwrap();
    fs::write(root.path().join("src/main.xen"), source).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_xenith"))
        .arg("run")
        .current_dir(root.path())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn one_statement_is_a_body() {
    let output = run(r#"
function absolute(value: float) -> float {
    if (value < 0.0) return -value;
    return value;
}

function sign(n: i32) -> string {
    if (n < 0) return "minus";
    else if (n == 0) return "zero";
    else return "plus";
}

function main() -> i32 {
    let names = ["a", "b"];
    for (name in names) echo(name);

    let mut total = 0;
    for (i in range(0, 5)) if (i > 2) total += i;

    let mut n = 0;
    while (n < 3) n += 1;

    for (let mut i = 0; i < 2; i += 1) echo("{i}");

    if (true) if (false) echo("inner"); else echo("nearest");

    echo("{absolute(-2.5)} {sign(-1)} {sign(0)} {sign(4)} {total} {n}");
    return 0;
}
"#);
    assert_eq!(output, "a\nb\n0\n1\nnearest\n2.5 minus zero plus 7 3\n");
}

fn first_error(source: &str) -> String {
    parse(Path::new("main.xen"), source).err().unwrap()[0]
        .message
        .clone()
}

#[test]
fn the_statement_still_ends_with_a_semicolon() {
    let source = "function main() -> i32 { if (true) echo(\"x\") return 0; }";
    assert_eq!(first_error(source), MISSING_SEMICOLON);
}

#[test]
fn a_let_needs_braces() {
    let source = "function main() -> i32 { if (true) let a = 1; return 0; }";
    assert_eq!(first_error(source), LET_AS_BODY);
}
