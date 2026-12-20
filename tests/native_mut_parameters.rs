//! `mut` parameters change the caller's variables.

use std::{path::Path, process::Command};

fn check(source: &str) -> Result<xenith::native::check::TypedProgram, Vec<String>> {
    let program = xenith::native::syntax::parse(Path::new("main.xen"), source)
        .map_err(|errors| errors.into_iter().map(|error| error.message).collect::<Vec<_>>())?;
    xenith::native::check::check(&program)
        .map_err(|errors| errors.into_iter().map(|error| error.message).collect())
}

fn output(source: &str) -> String {
    let checked = check(source).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let object = directory.path().join("main.o");
    xenith::native::codegen::emit_object(&checked, &object).unwrap();
    let executable = directory.path().join("main");
    xenith::native::codegen::link_host(&object, &executable).unwrap();
    let output = Command::new(executable).output().unwrap();
    assert!(output.status.success(), "{:?}", output.status);
    String::from_utf8(output.stdout).unwrap()
}

const SHAPES: &str = r#"
struct Point { x: float, y: float }
struct Body { name: string, at: Point, tags: list<string>, hits: i32 }

function move(mut body: Body, by: Point) -> null {
    body.at.x += by.x;
    body.at.y += by.y;
}
function body(name: string) -> Body {
    return Body { name: name, at: Point { x: 0.0, y: 0.0 }, tags: [name + "!"], hits: 0 };
}
"#;

#[test]
fn every_kind_of_place_can_be_changed() {
    let source = format!(
        r#"{SHAPES}
struct World {{ player: Body, count: i32 }}
function bump(mut n: i32) -> null {{ n += 1; }}
function shift(mut point: Point) -> null {{ point.x += 100.0; }}
function main() -> i32 {{
    let step = Point {{ x: 1.5, y: -2.0 }};
    let mut one = body("one");
    move(one, step);
    one.move(step);
    echo("{{one.name}} {{one.at.x}} {{one.at.y}} {{one.tags[0]}}");

    let mut world = World {{ player: body("two"), count: 0 }};
    move(world.player, step);
    bump(world.count);
    shift(world.player.at);
    echo("{{world.player.name}} {{world.player.at.x}} {{world.count}}");

    let mut bodies = [body("a"), body("b")];
    for (i in range(0, 2)) {{
        move(bodies[i], step);
        bump(bodies[i].hits);
        if (i == 1) {{ shift(bodies[i].at); }}
    }}
    echo("{{bodies[0].at.x}} {{bodies[1].at.x}} {{bodies[1].name}} {{bodies[1].hits}} {{step.x}}");

    let mut n = 1;
    if (n == 1) {{
        let mut n = 10;
        bump(n);
        echo("{{n}}");
    }}
    while (n < 5) {{ bump(n); }}
    echo("{{n}}");
    return 0;
}}
"#
    );
    assert_eq!(
        output(&source),
        "one 3.0 -4.0 one!\ntwo 101.5 1\n1.5 101.5 b 1 1.5\n11\n5\n"
    );
}

#[test]
fn changes_come_back_next_to_a_result() {
    let source = format!(
        r#"{SHAPES}
function rename(mut body: Body, name: string) -> string {{
    let old = body.name;
    if (name == "") {{ return "unchanged"; }}
    body.name = name + "?";
    body.tags = [name, old];
    return old;
}}
function swap(mut a: string, mut b: string) -> null {{
    let kept = a;
    a = b;
    b = kept;
}}
function take(mut items: list<string>) -> tuple<string, i32> {{
    let first = items[0];
    items = ["only " + first];
    return (first, len(items));
}}
function twice(mut n: i32) -> i32 {{
    let before = add(n);
    return add(n);
}}
function add(mut n: i32) -> i32 {{
    n += 1;
    return n * 10;
}}
function main() -> i32 {{
    let mut one = body("one");
    let old = rename(one, "two");
    let mut last = rename(one, "");
    echo("{{old}} {{one.name}} {{one.tags[1]}} {{last}}");
    last = one.rename("three");
    rename(one, "four");
    echo("{{last}} {{one.name}}");

    let mut left = "l" + "eft";
    let mut right = "r" + "ight";
    for (i in range(0, 3)) {{ swap(left, right); }}
    echo("{{left}} {{right}}");

    let mut items = ["x" + "y", "z"];
    let first = take(items);
    echo("{{first[0]}} {{first[1]}} {{len(items)}} {{items[0]}}");

    let mut n = 1;
    let result = twice(n);
    echo("{{n}} {{result}}");
    return 0;
}}
"#
    );
    assert_eq!(
        output(&source),
        "one two? one unchanged\ntwo? four?\nright left\nxy 1 1 only xy\n3 30\n"
    );
}

#[test]
fn mistakes_are_explained() {
    let problem = |body: &str| {
        let source = format!(
            "struct P {{ x: i32 }}\nfunction add(mut n: i32) -> i32 {{ n += 1; return n; }}\n\
             function both(mut a: P, mut b: P) -> null {{ a.x = b.x; }}\nfunction one() -> i32 {{ return 1; }}\n\
             function main() -> i32 {{\n{body}\nreturn 0; }}"
        );
        check(&source).err().unwrap_or_default().join("; ")
    };
    assert_eq!(problem("let mut n = 1; add(n);"), "");
    assert_eq!(problem("let n = 1; add(n);"), "immutable binding `n`");
    assert_eq!(
        problem("add(1 + 2);"),
        "`add` changes this argument, so it must be a variable"
    );
    assert_eq!(
        problem("let mut items = [1, 2]; add(items[one()]);"),
        "`add` changes this argument, so it must be a variable"
    );
    assert_eq!(
        problem("let mut n = 1; echo(\"{add(n)}\");"),
        "`add` changes its arguments, so call it in a statement of its own"
    );
    assert_eq!(
        problem("let mut n = 1; if (add(n) == 2) { n = 3; }"),
        "`add` changes its arguments, so call it in a statement of its own"
    );
    assert_eq!(
        problem("let add_one = add;"),
        "`add` changes its arguments, so it can't be used as a value"
    );
    assert_eq!(
        problem("let mut p = P { x: 1 }; both(p, p);"),
        "`both` would change `p` twice in one call"
    );
    assert_eq!(
        problem("let mut ps = [P { x: 1 }, P { x: 2 }]; both(ps[0], ps[1]);"),
        ""
    );
    assert_eq!(
        problem("let mut pair = (1, 2); add(pair[0]);"),
        "tuple elements cannot be changed"
    );
    assert_eq!(problem("let mut scores = {\"a\": 1}; add(scores[\"a\"]);"), "");
    assert_eq!(problem("let n: i32 = 1; for (n in [1]) { add(n); }"), "immutable binding `n`");
}

#[test]
fn a_function_that_panics_changes_nothing() {
    let source = r#"
function fail(mut n: i32) -> null {
    n = 5;
    panic("no");
}
function main() -> i32 {
    let mut n = 1;
    try { fail(n); } catch (problem) { echo("{problem.message} {n}"); }
    return 0;
}
"#;
    assert_eq!(output(source), "no 1\n");
}
