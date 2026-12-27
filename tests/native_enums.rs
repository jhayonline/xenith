use std::path::Path;
use std::process::Command;
use xenith::native::{
    check::check,
    codegen::{emit_object, link_host},
    syntax::parse,
};

#[test]
fn parses_native_enum_declarations_and_unit_variants() {
    let program = parse(
        Path::new("src/main.xen"),
        "enum Color { Red, Green } fn main() -> i32 { return 0; }",
    )
    .expect("enum source should parse");
    assert_eq!(program.enums.len(), 1);
    assert_eq!(program.enums[0].name, "Color");
    assert_eq!(program.enums[0].variants.len(), 2);
}

#[test]
fn compiles_native_unit_enum_variant() {
    let source =
        "enum Color { Red, Green } fn main() -> i32 { let color: Color = Color::Green; return 42; }";
    let program = parse(Path::new("src/main.xen"), source).unwrap();
    let typed = check(&program).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&typed, &object).unwrap();
    link_host(&object, &executable).unwrap();
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(42));
}

#[test]
fn compiles_native_payload_enum_variant() {
    let source = "enum Shape { Circle(float), Empty } fn main() -> i32 { let shape: Shape = Shape::Circle(2.0); return 42; }";
    let program = parse(Path::new("src/main.xen"), source).unwrap();
    let typed = check(&program).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&typed, &object).unwrap();
    link_host(&object, &executable).unwrap();
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(42));
}

#[test]
fn compiles_native_enum_match() {
    let source = "enum Color { Red, Green } fn main() -> i32 { let color: Color = Color::Green; return match color { Color::Red => 1 Color::Green => 42 }; }";
    let program = parse(Path::new("src/main.xen"), source).unwrap();
    let typed = check(&program).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&typed, &object).unwrap();
    link_host(&object, &executable).unwrap();
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(42));
}

#[test]
fn compiles_a_two_parameter_generic_outcome_enum_and_payload_match() {
    let source = r#"
enum Outcome<T, E> { Pass(T), Fail(E) }

function integer_result(succeeds: bool) -> Outcome<i64, i64> {
    if (succeeds) {
        return Outcome<i64, i64>::Pass(42i64);
    }
    return Outcome<i64, i64>::Fail(7i64);
}

function integer_value(result: Outcome<i64, i64>) -> i64 {
    return match result {
        Outcome<i64, i64>::Pass(value) => value
        Outcome<i64, i64>::Fail(error) => error
    };
}

function failure_result() -> Outcome<string, Error> {
    return Outcome<string, Error>::Fail(Error { message: "missing", code: "XEN5001", name: "Error", hint: "check the file path", function: "load", offset: 0i64, line: 0i64, column: 0i64, file: "input.json" });
}

function success_result() -> Outcome<string, Error> {
    let message: string = "ok";
    return Outcome<string, Error>::Pass(message);
}

function payload_matches(outcome: Outcome<string, Error>) -> bool {
    return match outcome {
        Outcome<string, Error>::Pass(value) => value == "ok"
        Outcome<string, Error>::Fail(error) => error.message == "missing"
    };
}

function is_failure(result: Outcome<string, Error>) -> bool {
    return match result {
        Outcome<string, Error>::Pass(value) => false
        Outcome<string, Error>::Fail(error) => true
    };
}

function main() -> i32 {
    if (integer_value(integer_result(true)) == 42i64
        && integer_value(integer_result(false)) == 7i64
        && is_failure(failure_result())
        && payload_matches(success_result())
        && payload_matches(failure_result())) {
        return 42;
    }
    return 1;
}
"#;
    let program = parse(Path::new("src/main.xen"), source).unwrap();
    let typed = check(&program).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&typed, &object).unwrap();
    link_host(&object, &executable).unwrap();
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(42));
}

#[test]
fn matches_generic_enum_variants_without_repeating_the_enum_type() {
    let source = r#"
enum Outcome<T, E> { Pass(T), Fail(E) }
function unwrap(result: Outcome<null, string>) -> null {
    return match (result) {
        Pass(value) => value
        Fail(error) => null
    };
}
function main() -> i32 {
    return match (Outcome<null, string>::Pass(null)) {
        Pass(value) => 42
        Fail(error) => 1
    };
}
"#;
    let program = parse(Path::new("src/main.xen"), source).unwrap();
    let typed = check(&program).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&typed, &object).unwrap();
    link_host(&object, &executable).unwrap();
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(42));
}

#[test]
fn lists_of_enums_with_enum_payloads_match_and_print() {
    // The shape OsXLand's key bindings use: actions such as
    // Action::Workspace(3) and Action::MoveFocus(Dir::Left) in a list.
    let source = r#"
    enum Dir { Left, Right }
    enum Action { Workspace(i64), MoveFocus(Dir), Close }
    fn describe(action: Action) -> string {
        return match action {
            Action::Workspace(number) => "workspace {number}"
            Action::MoveFocus(dir) => match dir {
                Dir::Left => "focus left"
                Dir::Right => "focus right"
            }
            Action::Close => "close"
        };
    }
    fn main() -> i32 {
        let actions: list<Action> = [Action::Workspace(3), Action::MoveFocus(Dir::Left), Action::MoveFocus(Dir::Right), Action::Close];
        for (action in actions) {
            echo(describe(action));
        }
        return len(actions);
    }"#;
    let program = parse(Path::new("main.xen"), source).unwrap();
    let typed = check(&program).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&typed, &object).unwrap();
    link_host(&object, &executable).unwrap();
    let output = Command::new(executable).output().unwrap();
    assert_eq!(output.status.code(), Some(4));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "workspace 3\nfocus left\nfocus right\nclose\n"
    );
}

#[test]
fn a_list_returned_from_a_match_outlives_its_subject() {
    let source = r#"
enum Found { Items(list<i32>), Nothing }
function items(found: Found) -> list<i32> {
    return match found { Items(list) => list  Nothing => [0] };
}
function main() -> i32 {
    let kept = items(Found::Items([40, 2]));
    let other: list<i32> = [7, 7];
    if (other[0] != 7) { return 1; }
    return kept[0] + kept[1];
}
"#;
    let directory = tempfile::tempdir().unwrap();
    let program = xenith::native::syntax::parse(std::path::Path::new("main.xen"), source).unwrap();
    let checked = xenith::native::check::check(&program).unwrap();
    let object = directory.path().join("main.o");
    xenith::native::codegen::emit_object(&checked, &object).unwrap();
    let executable = directory.path().join("main");
    xenith::native::codegen::link_host(&object, &executable).unwrap();
    assert_eq!(std::process::Command::new(executable).status().unwrap().code(), Some(42));
}

#[test]
fn match_arms_can_call_built_in_functions() {
    let source = r#"
enum Found { Items(list<i32>), Nothing }
function main() -> i32 {
    let found = Found::Items([1, 2, 3]);
    match (found) { Items(list) => echo("found {len(list)}")  Nothing => echo("nothing") }
    let size = match found { Items(list) => len(list)  Nothing => 0 };
    return size + 39;
}
"#;
    let directory = tempfile::tempdir().unwrap();
    let program = xenith::native::syntax::parse(std::path::Path::new("main.xen"), source).unwrap();
    let checked = xenith::native::check::check(&program).unwrap();
    let object = directory.path().join("main.o");
    xenith::native::codegen::emit_object(&checked, &object).unwrap();
    let executable = directory.path().join("main");
    xenith::native::codegen::link_host(&object, &executable).unwrap();
    let output = std::process::Command::new(executable).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&output.stdout), "found 3\n");
    assert_eq!(output.status.code(), Some(42));
}

#[test]
fn an_enum_has_room_for_a_struct_with_an_optional_value() {
    let source = r#"
struct Person {
    name: string,
    age: Option<string>,
    size: i32
}
enum Event {
    Quit,
    Joined(Person)
}

function size(event: Event) -> i32 {
    return match (event) {
        Joined(person) => person.size
        Quit => 0
    };
}

function main() -> i32 {
    return size(Joined(Person { name: "ann", age: Some("4"), size: 42 }));
}
"#;
    let program = parse(Path::new("src/main.xen"), source).unwrap();
    let typed = check(&program).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&typed, &object).unwrap();
    link_host(&object, &executable).unwrap();
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(42));
}

#[test]
fn an_enum_that_contains_itself_is_an_error() {
    let source = "enum Tree { Leaf, Node(Tree) } function main() -> i32 { return 0; }";
    let program = parse(Path::new("src/main.xen"), source).unwrap();
    let errors = check(&program).unwrap_err();
    assert_eq!(
        errors[0].message,
        "enum `Tree` contains itself: keep the inner value in a list"
    );
}
