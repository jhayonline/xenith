//! `json_decode<T>(text)`: a JSON document becomes a value of `T`, or an error that says
//! what doesn't fit and where. Also the types written in a call, `name<T>(...)`.

use std::{fs, path::Path, process::Command};
use xenith::native::{
    check::check,
    codegen::{emit_object, link_host},
    project::load_program,
    syntax::parse,
};

fn run_files(files: &[(&str, &str)], input: &str) -> String {
    let directory = tempfile::tempdir().unwrap();
    for (name, text) in files {
        fs::write(directory.path().join(name), text).unwrap();
    }
    fs::write(directory.path().join("input"), input).unwrap();
    let (program, _) = load_program(&directory.path().join("main.xen"))
        .unwrap_or_else(|error| panic!("{error}"));
    let typed = check(&program).unwrap_or_else(|errors| panic!("{errors:?}"));
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&typed, &object).unwrap();
    link_host(&object, &executable).unwrap();
    let output = Command::new(executable).current_dir(directory.path()).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap()
}

/// Runs the program for each line of `input` and gives what it wrote for each.
fn each(types: &str, wanted: &str, input: &[&str]) -> Vec<String> {
    let source = format!(
        r#"grab {{ read }} from "std::fs";
grab {{ split }} from "std::text";
{types}
function attempt(line: string) -> string {{
    try {{
        return json_encode(json_decode<{wanted}>(line));
    }} catch (error) {{
        return "{{error.code}} {{error.message}}";
    }}
    return "";
}}
function main() -> i32 {{
    let text = match read("input") {{
        Pass(text) => text
        Fail(error) => ""
    }};
    for (line in split(text, "\n")) echo(attempt(line));
    return 0;
}}
"#
    );
    let output = run_files(&[("main.xen", &source)], &input.join("\n"));
    let lines: Vec<String> = output.lines().map(str::to_owned).collect();
    assert_eq!(lines.len(), input.len());
    lines
}

fn errors(source: &str) -> Vec<String> {
    let program = parse(Path::new("main.xen"), source).unwrap();
    check(&program).err().unwrap_or_default().into_iter().map(|error| error.message).collect()
}

const TYPES: &str = r#"
enum Dir { Left, Right }
enum Action { Workspace(i64), Move(Dir), Close }
struct User {
    name: string,
    age: i32,
    email: Option<string>,
    tags: list<string> = ["new"],
    score: float = 1.5,
    dir: Dir = Dir::Left
}
struct All {
    users: list<User>,
    env: map<string, i64> = {},
    pair: tuple<i32, string> = (0, ""),
    actions: list<Action> = [],
    maybe: Option<bool> = Some(true)
}
"#;

#[test]
fn a_document_becomes_a_value() {
    let found = each(TYPES, "All", &[
        r#"{"users":[]}"#,
        r#" { "users" : [ {"age":3,"name":"Am\u00e9 \ud83d\ude00\n","other":[1,{"a":[]}]} , {"name":"B","n\u0061me":"C","age":-4,"email":"e","tags":[],"score":2,"dir":"Right"} ] , "env":{"a":1,"\"b":-9223372036854775808}, "pair":[-2147483648,"x"], "actions":["Close",{"Workspace":7},{"Move":"Right"}], "maybe":null } "#,
    ]);
    let value = |text: &str| serde_json::from_str::<serde_json::Value>(text).unwrap();
    assert_eq!(
        value(&found[0]),
        serde_json::json!({"users": [], "env": {}, "pair": [0, ""], "actions": [], "maybe": true})
    );
    assert_eq!(
        value(&found[1]),
        serde_json::json!({
            "users": [
                {"name": "Amé 😀\n", "age": 3, "tags": ["new"], "score": 1.5, "dir": "Left"},
                {"name": "C", "age": -4, "email": "e", "tags": [], "score": 2.0, "dir": "Right"}
            ],
            "env": {"a": 1, "\"b": i64::MIN},
            "pair": [i32::MIN, "x"],
            "actions": ["Close", {"Workspace": 7}, {"Move": "Right"}]
        })
    );
}

#[test]
fn errors_say_what_does_not_fit_and_where() {
    let cases = [
        ("", "not valid JSON: it ends too early"),
        ("[]", "expected an object, found a list"),
        ("{}", "users is missing"),
        (r#"{"users":[],}"#, "not valid JSON at line 1, column 13"),
        (r#"{"users":[{"name":"é","age":1},{"name":2}]}"#, "users[1].name: expected a string, found a number"),
        (r#"{"users":[{"name":null}]}"#, "users[0].name: expected a string, found null"),
        (r#"{"users":[{"name":"a"}]}"#, "users[0].age is missing"),
        (r#"{"users":[{"name":"a","age":1.0}]}"#, "users[0].age: expected a whole number"),
        (r#"{"users":[{"name":"a","age":2147483648}]}"#, "users[0].age: the number doesn't fit in an i32"),
        (r#"{"users":[{"name":"a","age":1,"email":5}]}"#, "users[0].email: expected a string, found a number"),
        (r#"{"users":[{"name":"a","age":1,"tags":null}]}"#, "users[0].tags: expected a list, found null"),
        (r#"{"users":[{"name":"a","age":1,"score":1e999}]}"#, "users[0].score: the number doesn't fit in a float"),
        (r#"{"users":[{"name":"a","age":1,"dir":"Up"}]}"#, "users[0].dir: expected one of Left, Right"),
        (r#"{"users":[{"name":"\ud800","age":1}]}"#, "users[0].name: JSON string has an unmatched Unicode surrogate"),
        (r#"{"users":[],"env":{"a":1,"b":9223372036854775808}}"#, "env.b: the number doesn't fit in an i64"),
        (r#"{"users":[],"env":{"a":-9223372036854775809}}"#, "env.a: the number doesn't fit in an i64"),
        (r#"{"users":[],"pair":[1]}"#, "pair: expected a list of 2, found 1"),
        (r#"{"users":[],"pair":[1,"",2]}"#, "pair: expected a list of 2, found 3"),
        (r#"{"users":[],"actions":["Close",{"Close":1}]}"#, "actions[1]: expected one of Workspace, Move, Close"),
        (r#"{"users":[],"actions":["Workspace"]}"#, "actions[0]: expected one of Workspace, Move, Close"),
        (r#"{"users":[],"actions":[{}]}"#, "actions[0]: expected an object with one field"),
        (r#"{"users":[],"actions":[{"Move":"Left","Workspace":1}]}"#, "actions[0]: expected an object with one field"),
        (r#"{"users":[],"actions":[{"Move":3}]}"#, "actions[0].Move: expected a string or an object, found a number"),
        (r#"{"users":[],"maybe":"yes"}"#, "maybe: expected true or false, found a string"),
    ];
    let found = each(TYPES, "All", &cases.map(|(text, _)| text));
    for ((text, message), found) in cases.iter().zip(found) {
        assert_eq!(found, format!("XEN-JSON {message}"), "for {text}");
    }
}

/// Everything that serde_json refuses is refused, and what it takes is taken, also after
/// changing one character of a valid document anywhere.
#[test]
fn invalid_documents_are_refused() {
    let mut texts: Vec<String> = [
        "01", "-", "-01", "1.", ".5", "1e", "1e+", "+1", "0x1", "1 2", "tru", "truex", "nul", "NaN", "\"", "\"\\x\"",
        "\"\\u12g4\"", "\"\t\"", "[", "]", "[1", "[1,", "[,1]", "[1 2]", "[1}", "{", "}", "{\"a\"}", "{\"a\":}", "{a:1}",
        "{\"a\":1,}", "{\"a\":1 \"b\":2}", "{\"a\":1]", "{1:2}", "{,}", ":", ",", "[]]", "{}{}", "'a'", "0", "-0", "1E5",
        "0.1e-2", "[[],{}]", "{\"\":{}}", " null ",
    ]
    .map(String::from)
    .to_vec();
    let base = r#"{"a":[1,-2.5e3,"x\n\u00e9"],"b":{"c":true,"d":null}}"#;
    for index in 0..base.len() {
        texts.push(format!("{}{}", &base[..index], &base[index + 1..]));
        for replacement in ["\"", ",", "}", "]", "[", ":", "0", "\\"] {
            texts.push(format!("{}{replacement}{}", &base[..index], &base[index + 1..]));
        }
    }
    // Each is in a field that the struct doesn't have, so only the syntax counts.
    let wrapped: Vec<String> = texts.iter().map(|text| format!("{{\"unknown\":{text}}}")).collect();
    let found = each("struct Any { x: i32 = 0 }", "Any", &wrapped.iter().map(String::as_str).collect::<Vec<_>>());
    let mut refused = 0;
    for (text, found) in wrapped.iter().zip(found) {
        let valid = serde_json::from_str::<serde_json::Value>(text).is_ok();
        assert_eq!(found == r#"{"x":0}"#, valid, "for {text}: {found}");
        assert!(valid || found.starts_with("XEN-JSON not valid JSON"), "for {text}: {found}");
        refused += usize::from(!valid);
    }
    assert!(refused > 100 && refused < wrapped.len(), "{refused}");
}

#[test]
fn deep_documents_are_refused_before_they_use_up_a_task() {
    let source = r#"grab { spawn, wait } from "std::task";
struct Node {
    name: string,
    values: tuple<float, float, float, float> = (0.0, 0.0, 0.0, 0.0),
    kids: list<Node> = []
}
function nested(depth: i32) -> string {
    let mut text = "{{\"name\":\"end\"}}";
    for (level in range(0, depth)) text = "{{\"name\":\"n\",\"kids\":[" + text + "]}}";
    return text;
}
function depth_of(node: Node) -> i32 { return len(node.kids) == 0 ? 1 : 1 + depth_of(node.kids[0]); }
function attempt(depth: i32) -> null {
    try {
        echo("{depth_of(json_decode<Node>(nested(depth)))}");
    } catch (error) {
        echo(error.message);
    }
}
function main() -> i32 {
    wait(spawn(fn() -> null { attempt(63); }));
    wait(spawn(fn() -> null { attempt(64); }));
    wait(spawn(fn() -> null { attempt(20000); }));
    return 0;
}
"#;
    let refused = "the JSON is nested more than 128 deep\n";
    assert_eq!(run_files(&[("main.xen", source)], ""), format!("64\n{refused}{refused}"));
}

#[test]
fn a_generic_function_passes_its_type_on() {
    let module = r#"
export struct Pair { left: i32, right: i32 = 7 }
export struct Body { text: string }
export function read<T>(body: Body) -> T { return json_decode<T>(body.text); }
export function swapped(text: string) -> Pair {
    let pair = json_decode<Pair>(text);
    return Pair { left: pair.right, right: pair.left };
}
export function count<T>(text: string) -> i32 { return len(json_decode<list<T>>(text)); }
"#;
    let source = r#"grab { read, Body, Pair, count } from "module";
grab * as other from "module";
struct Local { name: string }
function show<T>(value: T) -> string { return json_encode(value); }
function second<A, B>(text: string) -> B { return json_decode<tuple<A, B>>(text)[1]; }
function pick(first: bool, last: bool) -> string { return "{first} {last}"; }
struct Point { x: i32 }
function main() -> i32 {
    let body = Body { text: "{{\"name\":\"a\",\"left\":1}}" };
    echo(show(body.read<Local>()));
    echo(show(read<Pair>(body)));
    echo(show(Body { text: "[[1],[2,3]]" }.read<list<list<i64>>>()));
    let items = "[{{\"name\":\"a\"}}]";
    echo("{count<Local>(items)}");
    echo(second<i32, string>("[1,\"two\"]"));
    echo(show(other.swapped(body.text)));
    echo("{body.text.json_decode<Local>().name}");
    let point = Point { x: 1 };
    let b = 2;
    let c = 3;
    echo(pick(point.x < b, c > (b)));
    if (b < c) { if (c > (b)) echo("compared"); }
    return 0;
}
"#;
    assert_eq!(
        run_files(&[("main.xen", source), ("module.xen", module)], ""),
        "{\"name\":\"a\"}\n{\"left\":1,\"right\":7}\n[[1],[2,3]]\n1\ntwo\n{\"left\":7,\"right\":1}\na\ntrue true\ncompared\n"
    );
}

#[test]
fn a_function_of_the_program_named_json_decode_comes_first() {
    let source = r#"function json_decode(text: string) -> i32 { return len(text); }
function main() -> i32 {
    let size = json_decode("abc");
    echo("{size}");
    return 0;
}
"#;
    assert_eq!(run_files(&[("main.xen", source)], ""), "3\n");
}

#[test]
fn mistakes_are_reported() {
    let has = |source: &str, message: &str| {
        let found = errors(&format!("struct A {{ x: i32 }} {source}"));
        assert!(found.iter().any(|error| error.contains(message)), "{source}: {found:?}");
    };
    has("fn main() -> i32 { let a = json_decode(\"1\"); return 0; }", "json_decode needs the type to make");
    has("fn main() -> i32 { let a = json_decode<A, A>(\"1\"); return 0; }", "json_decode needs the type to make");
    has("fn main() -> i32 { let a = json_decode<A>(1); return 0; }", "json_decode takes one string");
    has("fn main() -> i32 { let a = json_decode<A>(); return 0; }", "json_decode takes one string");
    has("fn main() -> i32 { let a = json_decode<bytes>(\"1\"); return 0; }", "cannot decode `bytes` from JSON: bytes have no JSON form");
    has("fn main() -> i32 { let a = json_decode<map<i32, i32>>(\"1\"); return 0; }", "JSON object keys are strings");
    has("fn main() -> i32 { let a = json_decode<Nope>(\"1\"); return 0; }", "`Nope` is not a known type");
    has("fn f(x: i32) -> i32 { return x; } fn main() -> i32 { return f<i32>(1); }", "`f` takes no type arguments");
    has("fn f<T>(x: T) -> T { return x; } fn main() -> i32 { return f<i32, i32>(1); }", "`f` has 1 type parameter, but is given 2");
    has("fn f<T>(x: T) -> T { return x; } fn main() -> i32 { return f<string>(1); }", "argument 1");
    has("fn f<T>(x: string) -> i32 { return 1; } fn main() -> i32 { return f(\"\"); }", "write them, as in `f<string>(...)`");
    // The parts that decoders are made of trust their arguments, so programs can't use them.
    has("fn main() -> i32 { return host_json_i32(\"\", bytes(\"\"), 9i64); }", "host_json_i32");
}

#[test]
fn an_error_nobody_catches_points_at_the_call() {
    let directory = tempfile::tempdir().unwrap();
    let main = directory.path().join("main.xen");
    let source = "struct A { x: i32 }\nfunction main() -> i32 {\n    let text = \"[]\";\n    let a = json_decode<A>(text);\n    return a.x;\n}\n";
    fs::write(&main, source).unwrap();
    let (program, _) = load_program(&main).unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&check(&program).unwrap(), &object).unwrap();
    link_host(&object, &executable).unwrap();
    let output = Command::new(executable).output().unwrap();
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(error.contains(" in main at ") && error.contains("main.xen:4:"), "{error}");
    assert!(error.contains("expected an object, found a list"), "{error}");
}
