//! Statements end with `;`, and conditions are in parentheses.

use std::path::Path;

use xenith::native::syntax::{MISSING_PARENTHESES, MISSING_SEMICOLON, parse, parse_recovering};

/// The message of each error, and the source it points at.
fn errors(source: &str) -> Vec<(String, &str)> {
    let errors = parse(Path::new("main.xen"), source).err().unwrap_or_default();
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
    assert!(found.iter().all(|(message, _)| message == MISSING_SEMICOLON));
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
        let source = format!("function main() -> i32 {{ if {condition} {{ }} while {condition} {{ }} return 0; }}");
        let found = errors(&source);
        assert!(found.iter().all(|(message, _)| message == MISSING_PARENTHESES));
        assert!(found.iter().all(|(_, place)| *place == condition), "{found:?}");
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
