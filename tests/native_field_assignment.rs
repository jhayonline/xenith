//! Changing fields in place: `body.x = 1.0`, `bodies[i].position.x += 2.0`.

use std::{path::Path, process::Command};

fn check(source: &str) -> Result<xenith::native::check::TypedProgram, String> {
    let messages = |errors: Vec<xenith::native::syntax::Diagnostic>| {
        let messages: Vec<_> = errors.into_iter().map(|error| error.message).collect();
        messages.join("; ")
    };
    let program =
        xenith::native::syntax::parse(Path::new("main.xen"), source).map_err(messages)?;
    xenith::native::check::check(&program).map_err(messages)
}

fn output(source: &str) -> String {
    let checked = check(source).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let object = directory.path().join("main.o");
    xenith::native::codegen::emit_object(&checked, &object).unwrap();
    let executable = directory.path().join("main");
    xenith::native::codegen::link_host(&object, &executable).unwrap();
    let output = Command::new(executable).output().unwrap();
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{:?} {errors}", output.status);
    String::from_utf8(output.stdout).unwrap()
}

const TYPES: &str = r#"
struct Point { x: float, y: float }
struct Body { name: string, on: bool, position: Point, tags: list<i32>, hits: i32 }
function body(name: string) -> Body {
    return Body { name: name, on: true, position: Point { x: 1.0, y: 2.0 }, tags: [1], hits: 0 };
}
"#;

#[test]
fn fields_of_a_local_struct_change_in_place() {
    let source = r#"
function main() -> i32 {
    let mut one = body("one");
    let copy = one;
    one.position.x = 5.5;
    one.position.y += 1.0;
    one.name = "renamed";
    one.on = false;
    one.tags = [4, 5];
    one.hits = one.hits + 3;
    echo("{one.name} {one.on} {one.position.x} {one.position.y} {len(one.tags)} {one.hits}");
    echo("{copy.name} {copy.on} {copy.position.x} {copy.position.y} {len(copy.tags)} {copy.hits}");
    one.position = copy.position;
    let none: list<i32> = [];
    one.tags = none;
    echo("{one.position.x} {len(one.tags)} {len(copy.tags)}");
    return 0;
}
"#;
    assert_eq!(
        output(&format!("{TYPES}{source}")),
        "renamed false 5.5 3.0 2 3\none true 1.0 2.0 1 0\n1.0 0 1\n"
    );
}

#[test]
fn field_changes_survive_branches_and_loops() {
    let source = r#"
function main() -> i32 {
    let mut point = Point { x: 0.0, y: 0.0 };
    for (i in range(0, 10)) {
        if (i == 3) { skip; }
        if (i == 8) { stop; }
        if (i > 4) { point.x += 1.0; } else { point.y = point.y + 2.0; }
        for (j in range(0, 2)) { point.x += 0.5; }
    }
    let mut count = 0;
    while (count < 3) {
        count += 1;
        point.y -= 1.0;
        let mut point = Point { x: 100.0, y: 100.0 };
        point.x = 200.0;
    }
    try { point.x *= 2.0;
        panic("stop here"); } catch (error) { point.y /= 2.0; }
    echo("{point.x} {point.y}");
    return 0;
}
"#;
    assert_eq!(output(&format!("{TYPES}{source}")), "20.0 2.5\n");
}

#[test]
fn fields_inside_lists_and_maps_change_in_place() {
    let source = r#"
function main() -> i32 {
    let mut bodies = [body("a"), body("b"), body("c")];
    let shared: list<i32> = [7, 8, 9];
    for (i in range(0, len(bodies))) {
        bodies[i].position.x += 10.0;
        bodies[i].hits = i;
        bodies[i].name = "body {i}";
        bodies[i].tags = shared;
        bodies[i].on = i == 1;
    }
    let last = bodies[2];
    bodies[2].name = "gone";
    bodies[2].tags = [1];
    for (body in bodies) {
        echo("{body.name} {body.on} {body.position.x} {body.position.y} {len(body.tags)} {body.hits}");
    }
    echo("{last.hits} {len(last.tags)} {shared[2]}");
    let mut points: map<string, Point> = { "start": Point { x: 1.0, y: 1.0 } };
    points["start"].y = 9.0;
    echo("{points["start"].x} {points["start"].y}");
    let mut counts: list<i32> = [1, 2];
    counts[1] += 5;
    echo("{counts[1]}");
    try { bodies[3].hits = 1; } catch (error) { echo(error.message); }
    return 0;
}
"#;
    // Interpolated expressions can't contain string literals, so read the map first.
    let source = source.replace(
        r#"echo("{points["start"].x} {points["start"].y}");"#,
        r#"let start = points["start"];
    echo("{start.x} {start.y}");"#,
    );
    assert_eq!(
        output(&format!("{TYPES}{source}")),
        "body 0 false 11.0 2.0 3 0\nbody 1 true 11.0 2.0 3 1\ngone false 11.0 2.0 1 2\n\
         2 3 9\n1.0 9.0\n7\nindex out of bounds\n"
    );
}

#[test]
fn values_stored_in_a_list_outlive_it() {
    let source = r#"
function fill(keep: list<i32>) -> null {
    let mut rows: list<list<i32>> = [[1], [2]];
    let mut names: list<string> = ["a", "b"];
    rows[0] = keep;
    rows[1] = rows[0];
    rows[1] = rows[1];
    names[0] = "constant";
    names[1] = names[0];
    return null;
}
function main() -> i32 {
    let keep: list<i32> = [7, 7, 7];
    for (i in range(0, 5)) { fill(keep); }
    let other: list<i32> = [1, 1, 1];
    echo("{keep[0]} {keep[2]} {other[0]}");
    return 0;
}
"#;
    assert_eq!(output(source), "7 7 1\n");
}

#[test]
fn invalid_targets_are_explained() {
    let error = |body: &str| {
        check(&format!("{TYPES}function main() -> i32 {{ {body}\n return 0; }}")).unwrap_err()
    };
    let point = "let mut p = Point { x: 1.0, y: 1.0 };\n";
    assert_eq!(
        error("let p = Point { x: 1.0, y: 1.0 };\n p.x = 2.0;"),
        "immutable binding `p`"
    );
    assert_eq!(
        error(&format!("{point} p.x = \"two\";")),
        "type mismatch for `x`: expected `float`, found `string`"
    );
    assert!(error(&format!("{point} p.z = 2.0;")).contains('z'));
    assert_eq!(error("body(\"a\").hits = 1"), "invalid assignment target");
    assert_eq!(
        error(&format!("{point} let mut pair = (p, p);\n pair[0].x = 2.0;")),
        "tuple elements cannot be changed"
    );
    assert_eq!(
        error("let mut xs = [1];\n xs[len(xs) - 1] += 2;"),
        "compound assignment would evaluate its target twice"
    );
}
