//! `match` on a number, a char, a string or a bool: each case is one or more plain values,
//! and `_` takes the rest.

use std::{fs, path::Path, process::Command};
use xenith::native::{
    check::check,
    codegen::{emit_object, link_host},
    syntax::parse,
};

fn lines(source: &str) -> Vec<String> {
    let directory = tempfile::tempdir().unwrap();
    let main = directory.path().join("main.xen");
    fs::write(&main, source).unwrap();
    let (program, _) = xenith::native::project::load_program(&main).unwrap_or_else(|error| panic!("{error}"));
    let typed = check(&program).unwrap_or_else(|errors| panic!("{errors:?}"));
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&typed, &object).unwrap();
    link_host(&object, &executable).unwrap();
    let output = Command::new(executable).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap().lines().map(str::to_owned).collect()
}

/// What is wrong with a `main` of these statements.
fn errors(body: &str) -> Vec<String> {
    let source = format!("function main() -> i32 {{ {body} return 0; }}");
    let program = match parse(Path::new("main.xen"), &source) {
        Ok(program) => program,
        Err(errors) => return errors.into_iter().map(|error| error.message).collect(),
    };
    check(&program).err().unwrap_or_default().into_iter().map(|error| error.message).collect()
}

fn assert_error(body: &str, fragment: &str) {
    let found = errors(body);
    assert!(found.iter().any(|message| message.contains(fragment)), "{body}: {found:?}");
}

#[test]
fn a_match_picks_the_case_of_the_value() {
    let output = lines(
        r#"
function kind(letter: char) -> string {
    return match letter {
        'a' | 'e' | 'i' | 'o' | 'u' => "vowel"
        ' ' | '\n' => "space"
        _ => "other"
    };
}

function size(count: u8) -> string {
    return match count {
        0 => "none"
        1 | 2 | 3 => "few"
        255 => "full"
        _ => "many"
    };
}

function code(wide: i64) -> i32 {
    return match (wide) {
        -1 => 10
        5000000000 => 20
        _ => 0
    };
}

function answer(text: string) -> bool {
    return match text {
        "yes" | "y" => true
        _ => false
    };
}

function flag(on: bool) -> string {
    return match on {
        true => "on"
        false => "off"
    };
}

function pick<T>(which: i32, first: T, other: T) -> T {
    return match which {
        1 => first
        _ => other
    };
}

function main() -> i32 {
    echo("{kind('e')} {kind(' ')} {kind('z')}");
    echo("{size(0)} {size(2)} {size(255)} {size(9)}");
    echo("{code(-1)} {code(5000000000)} {code(7)}");

    let yes = answer("y" + "es");
    let no = answer("no");
    echo("{yes} {no} {flag(true)} {flag(false)}");

    let half = match 0.5 {
        0.5 => "half"
        _ => "not"
    };
    let huge = match 170141183460469231731687303715884105727i128 {
        170141183460469231731687303715884105727 => "most"
        _ => "less"
    };
    let picked = pick(1, "a", "b");
    echo("{half} {huge} {picked} {pick(2, 1.5, 2.5)}");

    return 0;
}
"#,
    );
    assert_eq!(
        output,
        ["vowel space other", "none few full many", "10 20 0", "true false on off", "half most a 2.5"]
    );
}

#[test]
fn the_value_matched_is_worked_out_once() {
    let output = lines(
        r#"
function next() -> i32 {
    echo("asked");

    return 3;
}

function main() -> i32 {
    let name = match next() {
        1 => "one"
        2 => "two"
        3 => "three"
        _ => "more"
    };
    echo(name);

    return 0;
}
"#,
    );
    assert_eq!(output, ["asked", "three"]);
}

#[test]
fn a_wrong_match_on_values_is_explained() {
    let count = "let count: u8 = 3;";
    for (cases, fragment) in [
        ("1 => 1 2 => 2", "match on `u8` is not exhaustive: add a `_` case"),
        ("300 => 1 _ => 2", "`300` does not fit in `u8`"),
        ("'x' => 1 _ => 2", "a case is `char`, but the value matched is `u8`"),
        ("1 | 1 => 1 _ => 2", "this value is a case of the match twice"),
        ("_ => 1 1 => 2", "`_` is for every other value, so it is the last case"),
        ("Left => 1 1 => 2 _ => 3", "a case of a match on `u8` is a value of it, or `_`"),
        ("1 => 1 _ => true", "match arms must have the same type"),
        ("count => 1 _ => 2", "match subject must be an enum, or its cases plain values"),
    ] {
        assert_error(&format!("{count} let found = match count {{ {cases} }};"), fragment);
    }
    assert_error("let on = true; let found = match on { true => 1 };", "match on `bool` is not exhaustive");
    assert_error("let pair = (1, 2); let found = match pair { 1 => 1 _ => 2 };", "only a number, a char, a string or a bool");
    assert_error("let found = match 1 { 1 + 1 => 1 _ => 2 };", "expected `=>`");
}
