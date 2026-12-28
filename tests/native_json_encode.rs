//! `serialize(value)` and `std::json` `encode`: any value whose type has a
//! JSON form becomes a JSON document, with field names as keys.

use std::{fs, path::Path, process::Command};
use xenith::native::{
    check::check,
    codegen::{emit_object, link_host},
    syntax::parse,
};

fn run(source: &str) -> String {
    let program = parse(Path::new("main.xen"), source).unwrap();
    let typed = check(&program).unwrap_or_else(|errors| panic!("{errors:?}"));
    let directory = tempfile::tempdir().unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&typed, &object).unwrap();
    link_host(&object, &executable).unwrap();
    let output = Command::new(executable).output().unwrap();
    assert!(output.status.success());
    String::from_utf8(output.stdout).unwrap()
}

fn errors(source: &str) -> Vec<String> {
    let program = parse(Path::new("main.xen"), source).unwrap();
    check(&program)
        .err()
        .unwrap_or_default()
        .into_iter()
        .map(|error| error.message)
        .collect()
}

#[test]
fn a_config_encodes_with_field_names_as_keys() {
    let stdout = run(r##"
    enum Dir { Left, Right }
    enum Action { Workspace(i64), MoveFocus(Dir), Close }
    struct Bind { mods: string, key: string, action: Action }
    struct Rule { app: string, title: Option<string> = None, float: bool = false }
    struct General { gaps_in: i32 = 8, opacity: float = 0.9, name: string = "say \"hi\"\n" }
    struct Config { general: General = General {}, binds: list<Bind> = [], rules: list<Rule> = [], env: map<string, i64> = {}, pair: tuple<i32, string> = (1, "x") }
    fn main() -> i32 {
        let config: Config = Config {
            binds: [Bind { mods: "SUPER", key: "1", action: Action::Workspace(1) }, Bind { mods: "SUPER", key: "H", action: Action::MoveFocus(Dir::Left) }, Bind { mods: "SUPER", key: "Q", action: Action::Close }],
            rules: [Rule { app: "Finder" }, Rule { app: "Safari", title: Some("Downloads"), float: true }]
        };
        echo(serialize(config));
        return 0;
    }"##);
    let value: serde_json::Value = serde_json::from_str(stdout.trim_end()).unwrap();
    assert_eq!(
        value,
        serde_json::json!({
            "general": {"gaps_in": 8, "opacity": 0.9, "name": "say \"hi\"\n"},
            "binds": [
                {"mods": "SUPER", "key": "1", "action": {"Workspace": 1}},
                {"mods": "SUPER", "key": "H", "action": {"MoveFocus": "Left"}},
                {"mods": "SUPER", "key": "Q", "action": "Close"}
            ],
            "rules": [
                {"app": "Finder", "float": false},
                {"app": "Safari", "title": "Downloads", "float": true}
            ],
            "env": {},
            "pair": [1, "x"]
        })
    );
}

#[test]
fn scalars_lists_maps_and_optional_values_encode() {
    let stdout = run(r#"
    struct Node { name: string, kids: list<Node> = [] }
    fn main() -> i32 {
        let nothing: Option<i32> = None;
        let something: Option<i32> = Some(4);
        let scores: map<string, i64> = {"a": 1};
        let tree: Node = Node { name: "root", kids: [Node { name: "leaf" }] };
        echo(serialize(nothing));
        echo(serialize(something));
        echo(serialize(scores));
        echo(serialize(tree));
        echo(serialize("tab\there"));
        echo(serialize(true));
        return 0;
    }"#);
    let lines: Vec<serde_json::Value> = stdout
        .lines()
        .map(|line| serde_json::from_str(line).unwrap_or_else(|error| panic!("{error}: {line}")))
        .collect();
    assert_eq!(lines[0], serde_json::Value::Null);
    assert_eq!(lines[1], serde_json::json!(4));
    assert_eq!(lines[2], serde_json::json!({"a": 1}));
    assert_eq!(lines[3], serde_json::json!({"name": "root", "kids": [{"name": "leaf", "kids": []}]}));
    assert_eq!(lines[4], serde_json::json!("tab\there"));
    assert_eq!(lines[5], serde_json::json!(true));
}

#[test]
fn types_without_a_json_form_are_reported() {
    let found = errors(r#"fn main() -> i32 { let data: bytes = bytes("x"); echo(serialize(data)); return 0; }"#);
    assert!(found.iter().any(|m| m.contains("cannot encode `bytes` as JSON: bytes have no JSON form")), "{found:?}");
    let found = errors("fn main() -> i32 { let m: map<i32, i32> = {1: 2}; echo(serialize(m)); return 0; }");
    assert!(found.iter().any(|m| m.contains("JSON object keys are strings")), "{found:?}");
    let found = errors("enum Shape { Rect(i32, i32) } fn main() -> i32 { echo(serialize(Shape::Rect(1, 2))); return 0; }");
    assert!(found.iter().any(|m| m.contains("variant `Rect` holds several values")), "{found:?}");
}

#[test]
fn std_json_encode_works_through_grab() {
    let directory = tempfile::tempdir().unwrap();
    let main = directory.path().join("main.xen");
    fs::write(
        &main,
        r#"grab { encode } from "std::json";
struct Gaps { inner: i32 = 4, outer: i32 = 8 }
function main() -> i32 {
    echo(encode(Gaps { outer: 10 }));
    return 0;
}
"#,
    )
    .unwrap();
    let (program, _) = xenith::native::project::load_program(&main).unwrap();
    let typed = check(&program).unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&typed, &object).unwrap();
    link_host(&object, &executable).unwrap();
    let output = Command::new(executable).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&output.stdout), "{\"inner\":4,\"outer\":10}\n");
}

#[test]
fn the_names_until_0_8_9_still_work() {
    let output = run(r#"
    fn main() -> i32 {
        echo(json_encode(json_decode<list<i32>>("[1, 2]")));
        return 0;
    }"#);
    assert_eq!(output, "[1,2]\n");
}

#[test]
fn optional_fields_get_commas_only_between_them() {
    let output = run(r#"
struct Four {
    a: Option<i32> = None,
    b: Option<i32> = None,
    c: i32 = 3,
    d: Option<string> = None
}

struct Loose {
    a: Option<i32> = None,
    b: Option<string> = None
}

struct Nothing {}

struct Holder {
    empty: Nothing,
    loose: list<Loose>,
    counts: map<string, i32>,
    last: bool
}

function main() -> i32 {
    echo(serialize(Four {}) + serialize(Four { a: Some(1) }) + serialize(Four { b: Some(2), d: Some("x") }));
    echo(serialize(Holder {
        empty: Nothing {},
        loose: [Loose {}, Loose { a: Some(1) }, Loose { b: Some("") }, Loose { a: Some(1), b: Some("2") }],
        counts: { "one": 1, "t\"wo": 2 },
        last: true
    }));

    return 0;
}
"#);
    // A terminal gets it on several lines, but this isn't one.
    let compact: String = output.split_whitespace().collect();
    assert_eq!(
        compact,
        concat!(
            r#"{"c":3}{"a":1,"c":3}{"b":2,"c":3,"d":"x"}"#,
            r#"{"empty":{},"loose":[{},{"a":1},{"b":""},{"a":1,"b":"2"}],"counts":{"one":1,"t\"wo":2},"last":true}"#
        )
    );
}

/// Each of these takes six bytes, more than any other character.
#[test]
fn a_text_of_control_characters_fits() {
    let output = run(r#"
function main() -> i32 {
    let first: string = deserialize("\"\\u0001\"");
    let last: string = deserialize("\"\\u001f\"");
    let mut text = "";
    for (i in range(0, 500)) text = text + first;
    let json = serialize(text);
    let back: string = deserialize(json);
    echo("{len(json)} {back == text}");

    # One that needs an escape at every place in a longer text.
    let mut wrong = 0;
    for (i in range(0, 40)) {
        for (mark in ["\"", "\\", "\n", last, "é", " "]) {
            let mut line = "";
            for (j in range(0, 40)) line = line + (i == j ? mark : "x");
            let read: string = deserialize(serialize(line));
            if (read != line) wrong = wrong + 1;
        }
    }
    echo("{wrong}");

    return 0;
}
"#);
    assert_eq!(output, "3002 true\n0\n");
}
