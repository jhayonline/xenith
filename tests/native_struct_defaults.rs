//! Struct fields with defaults, and struct literals that leave them out.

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
fn left_out_fields_take_their_defaults() {
    let output = run(r##"
    enum Dir { Left, Right }
    struct General { gaps_in: i32 = 8, gaps_out: i32 = 8, focus_follows_mouse: bool = true }
    struct Decoration { rounding: i64 = 10, border: string = "#ffffff", opacity: float = 0.9 }
    struct Notch { screenshots: bool = false, side: Dir = Dir::Left, apps: list<string> = [] }
    struct Config { general: General = General {}, name: string }
    fn describe(general: General) -> string {
        return "in={general.gaps_in} out={general.gaps_out} follow={general.focus_follows_mouse}";
    }
    fn main() -> i32 {
        echo(describe(General { gaps_in: 4 }));
        echo(describe(General {}));
        let decoration: Decoration = Decoration { border: "#00d5ff" };
        echo("rounding={decoration.rounding} border={decoration.border} opacity={decoration.opacity}");
        let notch: Notch = Notch { screenshots: true };
        echo("screenshots={notch.screenshots} apps={len(notch.apps)}");
        let config: Config = Config { name: "mine" };
        echo("{config.name} {describe(config.general)}");
        let explicit: Notch = Notch { apps: [] };
        return len(explicit.apps);
    }"##);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "in=4 out=8 follow=true\nin=8 out=8 follow=true\nrounding=10 border=#00d5ff opacity=0.9\nscreenshots=true apps=0\nmine in=8 out=8 follow=true\n"
    );
}

#[test]
fn a_field_without_a_default_is_still_required() {
    let found = errors("struct Config { name: string, gaps: i32 = 4 } fn main() -> i32 { let c: Config = Config { gaps: 1 }; return 0; }");
    assert!(found.iter().any(|m| m == "missing field `name`: it has no default"), "{found:?}");
}

#[test]
fn defaults_must_be_constants_of_the_field_type() {
    let found = errors("fn size() -> i32 { return 4; } struct G { gaps: i32 = size() } fn main() -> i32 { return 0; }");
    assert!(found.iter().any(|m| m.contains("default for field `gaps` of `G` must be a constant")), "{found:?}");
    let found = errors("struct G { gaps: i32 = \"wide\" } fn main() -> i32 { return 0; }");
    assert!(
        found.iter().any(|m| m.contains("default for field `gaps` of `G` has type `string`, but the field is `i32`")),
        "{found:?}"
    );
}

#[test]
fn a_default_that_contains_its_own_struct_is_an_error_not_a_hang() {
    // Node {} inside Node's own default would need another Node {} for its
    // kids, forever. This used to overflow the compiler's stack.
    let found = errors(
        "struct Node { value: i32 = 1, kids: list<Node> = [Node {}] } fn main() -> i32 { let root: Node = Node { value: 2 }; return root.value; }",
    );
    assert!(
        found.iter().any(|m| m.contains("default for field `kids` of `Node` builds a `Node` from its own defaults")),
        "{found:?}"
    );
    // A self-referencing type is fine when the default does not build one.
    let output = run(
        "struct Node { value: i32 = 1, kids: list<Node> = [] } fn main() -> i32 { let root: Node = Node { value: 2 }; return root.value + len(root.kids); }",
    );
    assert_eq!(output.status.code(), Some(2));
}

#[test]
fn an_empty_block_after_a_lowercase_name_is_still_a_block() {
    let output = run("fn main() -> i32 { let ready: bool = true; if (ready) {} return 7; }");
    assert_eq!(output.status.code(), Some(7));
}

#[test]
fn a_nested_literal_of_the_same_struct_gets_its_defaults() {
    // Only defaults the compiler inserts can expand forever. A Node the
    // program writes inside another Node's kids must still be filled.
    let output = run(
        "struct Node { value: i32 = 1, kids: list<Node> = [] } fn main() -> i32 { let root: Node = Node { kids: [Node { value: 5 }, Node {}] }; return root.value + root.kids[0].value + root.kids[1].value + len(root.kids[0].kids); }",
    );
    assert_eq!(output.status.code(), Some(7));
}

#[test]
fn a_spread_shows_that_the_rest_are_defaults() {
    let output = run(r#"
    struct Size { width: i32 = 3, height: i32 = 4 }
    struct Pair<T> { first: T, second: i32 = 2 }
    struct Window { title: string, size: Size = {}, tags: list<string> = ["a"] }
    fn area(size: Size) -> i32 { return size.width * size.height; }
    fn main() -> i32 {
        let window = Window { title: "x", ..Default::default() };
        let all = Size { ..Default::default() };
        let pair = Pair<string> { first: "p", ..Default::default(), };
        let nested = Window { title: "y", size: { width: 5, ..Default::default() }, ..Default::default() };
        echo("{window.title} {area(window.size)} {len(window.tags)} {area(all)} {pair.first}{pair.second}");
        echo("{area(nested.size)} {area({ ..Default::default() })}");
        return 0;
    }"#);
    assert_eq!(String::from_utf8_lossy(&output.stdout), "x 12 1 12 p2\n20 12\n");
}

#[test]
fn a_spread_fills_in_nothing_without_a_default() {
    let found = errors("struct A { name: string, size: i32 = 1 } fn main() -> i32 { let a = A { ..Default::default() }; return 0; }");
    assert_eq!(found, ["missing field `name`: it has no default"]);
}

#[test]
fn a_spread_is_last_and_only_of_defaults() {
    let message = |literal: &str| {
        let source = format!("struct A {{ x: i32 = 1, y: i32 = 2 }} fn main() -> i32 {{ let other = A {{}}; let a = A {{ {literal} }}; return 0; }}");
        parse(Path::new("main.xen"), &source).err().unwrap()[0].message.clone()
    };
    assert!(message("..Default::default(), x: 1").contains("has to be the last part"));
    assert!(message("x: 1, ..other").contains("only `..Default::default()`"));
}
