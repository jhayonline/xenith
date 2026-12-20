//! `condition ? then : otherwise` gives one of two values.

use std::{fs, process::Command};

/// Build a program and run it, returning what it printed, or the build's errors.
fn run(source: &str) -> Result<String, String> {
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
    if output.status.success() {
        Ok(String::from_utf8(output.stdout).unwrap())
    } else {
        Err(String::from_utf8(output.stderr).unwrap())
    }
}

#[test]
fn it_gives_one_of_two_values() {
    let output = run(r#"
enum Key {
    A,
    B
}

struct Ball {
    x: float,
    tag: string
}

function grade(score: i32) -> string {
    return score >= 90 ? "A" : score >= 80 ? "B" : "C";
}

function main() -> i32 {
    let held = true;
    let key: Key = held ? B : A;
    let maybe: Option<string> = held ? None : Some("x");
    let wide: i64 = held ? 1 : 2;
    let n: i64 = 7i64;
    let either = held ? 2 : n;
    let ball = Ball {
        x: held ? 1.5 : -1.5,
        tag: held ? "on" : "off"
    };
    let twice = fn(s: string) -> string => len(s) > 3 ? s : "{s}{s}";

    echo("{grade(95)} {grade(85)} {grade(10)} {wide} {either} {ball.x} {ball.tag}");
    let short = twice("ab");
    let long = twice("long");
    echo("{short} {long} {held ? 1 : 0}");
    match (key) {
        A => echo("A")
        B => echo("B")
    }
    match (maybe) {
        Some(value) => echo(value)
        None => echo("none")
    }
    return 0;
}
"#)
    .unwrap();
    assert_eq!(output, "A B C 1 2 1.5 on\nabab long 1\nB\nnone\n");
}

#[test]
fn only_the_chosen_value_is_worked_out() {
    let output = run(r#"
function loud(text: string) -> string {
    echo("made {text}");
    return text;
}

function main() -> i32 {
    let a = true ? loud("yes") : loud("no");
    let b = false ? loud("yes") : loud("no");
    echo("{a} {b}");
    return 0;
}
"#)
    .unwrap();
    assert_eq!(output, "made yes\nmade no\nyes no\n");
}

#[test]
fn lists_and_text_stay_valid() {
    let output = run(r#"
function pick(flag: bool, left: list<string>, right: list<string>) -> list<string> {
    return flag ? left : right;
}

function main() -> i32 {
    let left = ["a", "b"];
    let right = ["c"];
    let name = "Ama";
    let mut count = 0;
    let mut letters = 0;

    for (i in range(0, 1000)) {
        count += len(pick(i > 500, left, right));
        let chosen = i > 500 ? name : "{name}!";
        letters += len(chosen);
    }

    let made = true ? [1, 2, 3] : [4];
    echo("{count} {letters} {left[1]} {right[0]} {name} {len(made)}");
    return 0;
}
"#)
    .unwrap();
    assert_eq!(output, "1499 3501 b c Ama 3\n");
}

#[test]
fn mistakes_are_named() {
    let both = run("function main() -> i32 { let a = true ? 1 : \"x\"; return 0; }").unwrap_err();
    assert!(
        both.contains("both values of `? :` must have the same type, found `i32` and `string`"),
        "{both}"
    );
    let condition = run("function main() -> i32 { let a = 3 ? 1 : 2; return 0; }").unwrap_err();
    assert!(
        condition.contains("the condition of `? :` must be `bool`, found `i32`"),
        "{condition}"
    );
    let colon = run("function main() -> i32 { let a = true ? 1; return 0; }").unwrap_err();
    assert!(colon.contains("expected `:`"), "{colon}");
}
