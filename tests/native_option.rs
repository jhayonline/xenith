//! The built-in `Option<T>`: `Some(value)` or `None`, written without the
//! enum's name wherever the expected type is known.

use std::{path::Path, process::Command};
use xenith::native::{
    check::check,
    codegen::{emit_object, link_host},
    syntax::parse,
};

fn run(source: &str) -> std::process::Output {
    let program = parse(Path::new("main.xen"), source).unwrap();
    let typed = check(&program).unwrap_or_else(|errors| panic!("{errors:?}"));
    let directory = tempfile::tempdir().unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&typed, &object).unwrap();
    link_host(&object, &executable).unwrap();
    Command::new(executable).output().unwrap()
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
fn optional_fields_arguments_returns_and_matches() {
    let output = run(r#"
    struct Rule { app: string, title: Option<string> = None, float: bool = false, workspace: Option<i64> = None }
    fn describe(rule: Rule) -> string {
        let title: string = match rule.title {
            Some(text) => text
            None => "(any title)"
        };
        let workspace: i64 = match rule.workspace {
            Some(number) => number
            None => 0
        };
        return "{rule.app} {title} float={rule.float} ws={workspace}";
    }
    fn first_word(text: string) -> Option<string> {
        if (len(text) == 0) { return None; }
        return Some(text);
    }
    fn main() -> i32 {
        echo(describe(Rule { app: "com.apple.finder" }));
        echo(describe(Rule { app: "Safari", title: Some("Downloads"), float: true, workspace: Some(3) }));
        let nothing: Option<string> = first_word("");
        if (nothing == None) { echo("empty is None"); }
        let values: list<Option<i64>> = [Some(1), None, Some(3)];
        let mut total: i64 = 0;
        for (value in values) {
            total = total + match value {
                Some(n) => n
                None => 0
            };
        }
        echo("total {total}");
        return 0;
    }"#);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "com.apple.finder (any title) float=false ws=0\nSafari Downloads float=true ws=3\nempty is None\ntotal 4\n"
    );
}

#[test]
fn optional_values_report_mistakes() {
    let found = errors("fn main() -> i32 { let x: Option<string> = Some(3); return 0; }");
    assert!(found.iter().any(|m| m.contains("`Some` expects `string`, found `i32`")), "{found:?}");
    let found = errors("fn main() -> i32 { let x: Option<i32> = Some(1, 2); return 0; }");
    assert!(found.iter().any(|m| m.contains("takes 1 value")), "{found:?}");
    let found = errors("fn size() -> i32 { return 4; } struct G { gaps: Option<i32> = Some(size()) } fn main() -> i32 { return 0; }");
    assert!(found.iter().any(|m| m.contains("must be a constant")), "{found:?}");
}

#[test]
fn a_program_with_its_own_option_keeps_it() {
    let output = run(r#"
    enum Option { Yes, No }
    fn main() -> i32 {
        let answer: Option = Option::Yes;
        return match answer {
            Option::Yes => 42
            Option::No => 1
        };
    }"#);
    assert_eq!(output.status.code(), Some(42));
}

#[test]
fn some_without_an_expected_type_is_an_option_of_its_value() {
    let output = run(r#"
    struct Todo { title: string }

    function show(value: Option<i32>) -> string {
        return match value {
            Some(number) => "{number}"
            None => "none"
        };
    }

    function main() -> i32 {
        let one = Some(1);
        let yes = true;
        let first = yes ? Some(2) : None;
        let second = yes ? None : Some(3);
        let mut later = Some(4);
        later = None;
        echo(show(one) + " " + show(first) + " " + show(second) + " " + show(later));

        let todo = Some(Todo { title: "Buy " + "milk" });
        echo(match todo {
            Some(todo) => todo.title
            None => "nothing"
        });

        let names = Some(["Ama", "Kofi"]);
        echo(match names {
            Some(names) => names[1]
            None => "nobody"
        });
        return 0;
    }"#);
    assert_eq!(String::from_utf8_lossy(&output.stdout), "1 2 none none\nBuy milk\nKofi\n");
}

#[test]
fn arms_of_a_match_take_the_expected_type() {
    let output = run(r#"
    struct Point { x: i32, y: i32 }

    function next(value: Option<i32>) -> Option<i32> {
        return match value {
            Some(number) => Some(number + 1)
            None => None
        };
    }

    function point(value: Option<i32>) -> Point {
        return match value {
            Some(number) => { x: number, y: 1 }
            None => { x: 0, y: 0 }
        };
    }

    function main() -> i32 {
        let more = match next(Some(1)) {
            None => None
            Some(number) => Some("{number}")
        };
        echo(match more {
            Some(text) => text
            None => "none"
        });

        let size: i64 = match next(None) {
            Some(number) => 1
            None => 2
        };
        echo("{size} {point(Some(7)).x}");
        return 0;
    }"#);
    assert_eq!(String::from_utf8_lossy(&output.stdout), "2\n2 7\n");
}

#[test]
fn arms_give_generic_functions_the_type_of_their_binding() {
    let output = run(r#"
    struct Todo { id: i32 }
    enum Answer { Text(string), Number(i64), Nothing }

    function find_todo(id: i32) -> Option<Todo> {
        if (id == 0) return None;

        return Some(Todo { id: id });
    }

    function encode<T>(value: T) -> string { return json_encode(value); }

    function show(answer: Answer) -> string {
        return match answer {
            Text(value) => encode(value)
            Number(value) => encode(value)
            Nothing => encode(false)
        };
    }

    function main() -> i32 {
        # The binding hides this one, which has another type.
        let todo = "outer";
        echo(match find_todo(3) {
            Some(todo) => encode(todo)
            None => encode(todo)
        });
        echo(show(Text("a")) + show(Number(5i64)) + show(Nothing));

        let found = match find_todo(4) {
            Some(todo) => todo
            None => Todo { id: 0 }
        };
        echo(encode(found) + encode(Some(1)) + encode(true ? None : Some("b")));
        return 0;
    }"#);
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "{\"id\":3}\n\"a\"5false\n{\"id\":4}1null\n"
    );
}

#[test]
fn options_without_a_type_say_what_is_missing() {
    let found = errors("fn main() -> i32 { let x = None; return 0; }");
    assert!(found.iter().any(|m| m.contains("what type this `None` has")), "{found:?}");
    let found = errors("fn main() -> i32 { let x = Some((1, 2)); return 0; }");
    assert!(found.iter().any(|m| m.contains("an `Option` can't hold")), "{found:?}");
    let found = errors("fn main() -> i32 { let x = Some(missing); return 0; }");
    assert_eq!(found, ["unknown name `missing`"]);
    let found = errors("fn main() -> i32 { let x = true ? Some(1) : Some(\"a\"); return 0; }");
    assert!(found.iter().any(|m| m.contains("`Some` expects `i32`, found `string`")), "{found:?}");
}
