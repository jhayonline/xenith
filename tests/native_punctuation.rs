//! Statements end with `;`, and conditions are in parentheses.

use std::path::Path;

use xenith::native::syntax::{parse, parse_recovering, MATCH_ON_VALUE, MISSING_PARENTHESES, MISSING_SEMICOLON};

/// The message of each error, and the source it points at.
fn errors(source: &str) -> Vec<(String, &str)> {
    let errors = parse(Path::new("main.xen"), source)
        .err()
        .unwrap_or_default();
    errors
        .into_iter()
        .map(|error| {
            let span = error.span.unwrap();
            (error.message, &source[span.start..span.end])
        })
        .collect()
}

#[test]
fn statements_and_declarations_need_a_semicolon() {
    let source = r#"
grab { read } from "std::fs"
const LIMIT: i32 = 3
external function beep() -> null
function main() -> i32 {
    let mut count = 0
    count += 1
    while (true) {
        stop
    }
    echo("{count}")
    return 0
}
"#;
    let found = errors(source);
    assert!(found
        .iter()
        .all(|(message, _)| message == MISSING_SEMICOLON));
    let places: Vec<_> = found.iter().map(|(_, place)| *place).collect();
    assert_eq!(
        places,
        ["\"std::fs\"", "3", "null", "0", "1", "stop", ")", "0"]
    );
}

#[test]
fn blocks_need_no_semicolon() {
    let source = r#"
struct Point {
    x: i32
}
enum State { On, Off }
function nothing() -> null { return; }
function main() -> i32 {
    if (true) { nothing(); } else if (false) { nothing(); } else { nothing(); }
    for (i in [1]) { echo("{i}"); }
    for (let mut i = 0; i < 2; i += 1) { skip; }
    try { nothing(); } catch (error) { echo(error.message); }
    match (State::On) {
        On => echo("on")
        Off => echo("off")
    }
    return 0;
}
"#;
    assert_eq!(errors(source), []);
}

#[test]
fn conditions_need_parentheses() {
    let check = |condition: &str| {
        let source = format!(
            "function main() -> i32 {{ if {condition} {{ }} while {condition} {{ }} return 0; }}"
        );
        let found = errors(&source);
        assert!(found
            .iter()
            .all(|(message, _)| message == MISSING_PARENTHESES));
        assert!(
            found.iter().all(|(_, place)| *place == condition),
            "{found:?}"
        );
        found.len()
    };
    assert_eq!(check("true"), 2);
    assert_eq!(check("(1 < 2) && (2 < 3)"), 2);
    assert_eq!(check("len([1]) == (1)"), 2);
    assert_eq!(check("(true)"), 0);
    assert_eq!(check("((1 < 2) && (2 < 3))"), 0);
}

#[test]
fn editors_still_get_the_program_without_punctuation() {
    let source = "function main() -> i32 { if true { return 1 } return 0 }";
    let (program, errors) = parse_recovering(Path::new("main.xen"), source);
    assert_eq!(program.unwrap().functions.len(), 1);
    assert_eq!(errors.len(), 3);
}

#[test]
fn packages_of_the_previous_edition_still_build() {
    let root = tempfile::tempdir().unwrap();
    let write = |path: &str, text: &str| {
        let path = root.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    let manifest = |name: &str, edition: &str| {
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"{edition}\"\n")
    };
    write("old/xenith.toml", &manifest("old", "2027"));
    write(
        "old/src/lib.xen",
        "export const LIMIT: i32 = 3\nexport function cap(n: i32) -> i32 {\n    if n > LIMIT { return LIMIT }\n    return n\n}\n",
    );
    let main =
        "grab { cap } from \"old\";\nfunction main() -> i32 { echo(\"{cap(9)}\"); return 0; }\n";
    let dependency = "\n[dependencies]\nold = { path = \"../old\" }\n";
    write("app/xenith.toml", &(manifest("app", "2028") + dependency));
    write("app/src/main.xen", main);

    let check = || {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_xenith"))
            .arg("run")
            .current_dir(root.path().join("app"))
            .output()
            .unwrap();
        (
            output.status.success(),
            String::from_utf8(output.stdout).unwrap(),
            String::from_utf8(output.stderr).unwrap(),
        )
    };
    let (ok, out, err) = check();
    assert!(ok && out.ends_with("3\n"), "{out}{err}");

    // The program itself follows its own edition.
    write("app/src/main.xen", &main.replace(';', ""));
    let (ok, _, err) = check();
    assert!(!ok && err.contains(MISSING_SEMICOLON), "{err}");
    write("app/xenith.toml", &(manifest("app", "2027") + dependency));
    let (ok, out, err) = check();
    assert!(ok && out.ends_with("3\n"), "{out}{err}");
}

#[test]
fn bytes_literals_read_escapes_like_text() {
    let source = "function main() -> i32 { let data = bytes(\"a\\r\\n\\\"b\\\\\"); return 0; }";
    let program = parse(Path::new("main.xen"), source).unwrap();
    let text = format!("{:?}", program.functions[0].body);
    assert!(text.contains(r#"Bytes("a\r\n\"b\\""#), "{text}");
}

#[test]
fn a_match_on_values_is_explained_despite_closures_after_it() {
    for (value, case) in [("name", "\"a\""), ("3", "3"), ("true", "true")] {
        let source = format!(
            "function main() -> i32 {{\n    let first = fn(name: string) -> i32 => match {value} {{\n        {case} => 1\n        _ => 2\n    }};\n    let second = fn(name: string) -> string => name;\n    let third = async fn(name: string) -> string => name;\n    return 0;\n}}\n"
        );
        assert_eq!(errors(&source), [(MATCH_ON_VALUE.to_owned(), case)]);
    }
}

#[test]
fn a_later_function_is_still_checked_after_an_error() {
    let source = "function one() -> i32 {\n    let = 3;\n    let next = fn(a: i32) -> i32 => a;\n    return 0;\n}\nfunction 2() -> i32 { return 0; }\n";
    let found = errors(source);
    assert!(found.iter().any(|(_, at)| *at == "="), "{found:?}");
}
