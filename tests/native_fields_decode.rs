//! `fields_decode<T>(fields)`: the fields of a form, which are all text, become a struct.

use std::{fs, process::Command};
use xenith::native::{
    check::check,
    codegen::{emit_object, link_host},
    project::load_program,
    syntax::parse,
};

const TYPES: &str = r#"
enum Size {
    Small,
    Large
}
struct Order {
    name: string,
    count: i32,
    total: i64 = 5i64,
    price: float = 1.5,
    gift: bool = false,
    note: Option<string>,
    age: Option<i32>,
    size: Size = Size::Small,
    tags: list<string> = [],
    numbers: list<i32> = []
}
"#;

/// Each case is the fields, as Xenith source, and gives the struct as JSON or the error.
fn decode(cases: &[&str]) -> Vec<String> {
    let calls: String = cases.iter().map(|case| format!("    echo(attempt({case}));\n")).collect();
    let source = format!(
        r#"{TYPES}
function none() -> list<string> {{
    let none: list<string> = [];

    return none;
}}
function read<T>(fields: map<string, list<string>>) -> T {{
    return fields_decode<T>(fields);
}}
function attempt(fields: map<string, list<string>>) -> string {{
    try {{
        return json_encode(read<Order>(fields));
    }} catch (error) {{
        return error.message;
    }}
    return "";
}}
function main() -> i32 {{
{calls}    return 0;
}}
"#
    );
    let directory = tempfile::tempdir().unwrap();
    fs::write(directory.path().join("main.xen"), source).unwrap();
    let (program, _) = load_program(&directory.path().join("main.xen")).unwrap_or_else(|error| panic!("{error}"));
    let typed = check(&program).unwrap_or_else(|errors| panic!("{errors:?}"));
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&typed, &object).unwrap();
    link_host(&object, &executable).unwrap();
    let output = Command::new(executable).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let lines: Vec<String> = String::from_utf8(output.stdout).unwrap().lines().map(str::to_owned).collect();
    assert_eq!(lines.len(), cases.len());
    lines
}

fn errors(source: &str) -> Vec<String> {
    let program = parse("main.xen".as_ref(), source).unwrap();
    check(&program).unwrap_err().into_iter().map(|error| error.message).collect()
}

#[test]
fn texts_become_the_types_of_the_fields() {
    let found = decode(&[
        r#"{ "name": ["Ada"], "count": ["3"] }"#,
        r#"{ "name": ["a \"b\"\\ é\n"], "count": [" -007 "], "total": ["9223372036854775807"], "price": [".5"], "gift": ["on"], "note": ["hi"], "age": ["30"], "size": ["Large"], "tags": ["x", "", "z"], "numbers": ["1", "2"] }"#,
        r#"{ "name": [""], "count": ["1", "2"], "note": [""], "age": [""], "gift": ["0"], "other": ["ignored"], "price": ["-1e2"] }"#,
    ]);
    let rest = r#""total":5,"price":1.5,"gift":false,"size":"Small","tags":[],"numbers":[]}"#;
    assert_eq!(found[0], format!(r#"{{"name":"Ada","count":3,{rest}"#));
    assert_eq!(
        found[1],
        r#"{"name":"a \"b\"\\ é\n","count":-7,"total":9223372036854775807,"price":0.5,"gift":true,"note":"hi","age":30,"size":"Large","tags":["x","","z"],"numbers":[1,2]}"#
    );
    assert_eq!(
        found[2],
        r#"{"name":"","count":1,"total":5,"price":-100.0,"gift":false,"size":"Small","tags":[],"numbers":[]}"#
    );
}

#[test]
fn what_does_not_fit_says_where_and_why() {
    let with = |more: &str| format!(r#"{{ "name": ["Ada"], "count": ["3"], {more} }}"#);
    let long = format!(r#""age": ["{}"]"#, "é".repeat(50));
    let cases = [
        (r#"{ "name": ["Ada"] }"#.to_string(), "count is missing"),
        (r#"{ "name": ["Ada"], "count": none() }"#.to_string(), "count is missing"),
        (r#"{ "name": ["Ada"], "count": [""] }"#.to_string(), "count: expected a whole number, found nothing"),
        (r#"{ "name": ["Ada"], "count": ["abc"] }"#.to_string(), r#"count: expected a whole number, found "abc""#),
        (with(r#""age": ["1.5"]"#), r#"age: expected a whole number, found "1.5""#),
        (with(r#""age": ["99999999999"]"#), "age: the number doesn't fit in an i32"),
        (with(r#""age": ["-"]"#), r#"age: expected a whole number, found "-""#),
        (with(r#""price": ["."]"#), r#"price: expected a number, found ".""#),
        (with(r#""price": ["1e999"]"#), "price: the number doesn't fit in a float"),
        (with(r#""price": ["nan"]"#), r#"price: expected a number, found "nan""#),
        (with(r#""gift": ["maybe"]"#), r#"gift: expected true or false, found "maybe""#),
        (with(r#""size": ["Huge"]"#), "size: expected one of Small, Large"),
        (with(r#""numbers": ["1", "x"]"#), r#"numbers[1]: expected a whole number, found "x""#),
        (with(&long), &format!(r#"age: expected a whole number, found "{}...""#, "é".repeat(30))),
    ];
    let sources: Vec<&str> = cases.iter().map(|(source, _)| source.as_str()).collect();
    let expected: Vec<&str> = cases.iter().map(|(_, message)| *message).collect();
    assert_eq!(decode(&sources), expected);
}

#[test]
fn json_stays_strict() {
    let source = r#"struct User {
    age: i32
}
function main() -> i32 {
    try {
        let user = json_decode<User>("{{\"age\":\"30\"}}");
    } catch (error) {
        echo(error.message);
    }
    return 0;
}"#;
    let directory = tempfile::tempdir().unwrap();
    let typed = check(&parse("main.xen".as_ref(), source).unwrap()).unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&typed, &object).unwrap();
    link_host(&object, &executable).unwrap();
    let output = Command::new(executable).output().unwrap();
    assert_eq!(String::from_utf8(output.stdout).unwrap(), "age: expected a whole number, found a string\n");
}

#[test]
fn only_structs_of_simple_values_can_be_made() {
    let program = |types: &str, call: &str| {
        format!("{types}\nfunction main() -> i32 {{\n    let fields: map<string, list<string>> = {{}};\n    let made = {call};\n    return 0;\n}}")
    };
    let inner = "struct Inner { x: i32 }\nstruct Outer { inner: Inner }";
    let found = errors(&program(inner, "fields_decode<Outer>(fields)"));
    assert!(found[0].starts_with("cannot make `Outer` from fields: `inner` is a `Inner`"), "{found:?}");
    assert_eq!(errors(&program("", "fields_decode<i32>(fields)"))[0], "cannot make `i32` from fields: it isn't a struct");
    assert!(errors(&program("", "fields_decode(fields)"))[0].starts_with("fields_decode needs the type to make"));
    let text = errors(&program("struct A { x: i32 }", "fields_decode<A>(\"x=1\")"));
    assert_eq!(text[0], "fields_decode takes one `map<string, list<string>>`");
}
