//! `map[key] = value` adds a key that the map doesn't have, and maps stay fast and in
//! order however many keys they get.

use std::{path::Path, process::Command};

/// Runs a program and gives what it prints.
fn run(source: &str) -> String {
    let program = xenith::native::syntax::parse(Path::new("main.xen"), source).unwrap();
    let checked = xenith::native::check::check(&program).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let object = directory.path().join("main.o");
    xenith::native::codegen::emit_object(&checked, &object).unwrap();
    let executable = directory.path().join("main");
    xenith::native::codegen::link_host(&object, &executable).unwrap();
    // Freed memory is overwritten, so that using it afterwards shows.
    let output = Command::new(executable)
        .env("MallocScribble", "1")
        .env("MALLOC_PERTURB_", "85")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn assignment_adds_a_key_or_replaces_its_value() {
    let output = run(r#"
function main() -> i32 {
    let mut counts: map<string, i32> = {};

    for (word in ["b", "a", "b", "c", "b"]) {
        if (contains(counts, word)) {
            counts[word] = counts[word] + 1;
        } else {
            counts[word] = 1;
        }
    }

    for (word, count in counts) echo("{word} {count}");
    echo("{len(counts)}");
    return 0;
}
"#);
    assert_eq!(output, "b 3\na 1\nc 1\n3\n");
}

#[test]
fn many_keys_can_be_added_found_and_removed() {
    let output = run(r#"
function main() -> i32 {
    let mut squares: map<string, i64> = {};
    for (i in range(0i64, 5000i64)) squares["key{i}"] = i * i;

    let mut removed = 0;
    for (i in range(0, 5000)) {
        if (i / 3 * 3 == i) removed = removed + remove(squares, "key{i}");
    }
    let again = remove(squares, "key0");
    echo("{removed} {len(squares)} {again}");

    let mut wrong = 0;
    for (i in range(0i64, 5000i64)) {
        let key = "key{i}";
        let kept = i / 3i64 * 3i64 != i;
        if (contains(squares, key) != kept) wrong = wrong + 1;
        if (kept) {
            if (squares[key] != i * i) wrong = wrong + 1;
        }
    }

    squares["key0"] = 7i64;
    let mut last = "";
    let mut seen = 0;
    for (key in squares) {
        last = key;
        seen = seen + 1;
    }

    let added = squares["key0"];
    echo("{wrong} {seen} {last} {added}");
    return 0;
}
"#);
    assert_eq!(output, "1667 3333 0\n0 3334 key0 7\n");
}

#[test]
fn a_loop_does_not_visit_the_keys_its_body_adds() {
    let output = run(r#"
function main() -> i32 {
    let mut names: map<string, i32> = {"a": 1, "b": 2};
    for (name, value in names) names[name + "+"] = value * 10;
    for (name, value in names) echo("{name} {value}");
    return 0;
}
"#);
    assert_eq!(output, "a 1\nb 2\na+ 10\nb+ 20\n");
}

#[test]
fn added_values_live_as_long_as_the_map() {
    let output = run(r#"
struct Group {
    name: string,
    members: list<string>
}

struct Tagged {
    tag: Option<i32>,
    items: list<i32>
}

function group(name: string) -> Group {
    return Group { name: name, members: [name + "1", name + "2"] };
}

function fill(mut groups: map<string, Group>) -> null {
    for (i in range(0, 40)) groups["g{i}"] = group("n{i}");

    return null;
}

function main() -> i32 {
    let mut lists: map<string, list<i32>> = {};
    for (i in range(0, 40)) {
        let mut items = [i, i + 1];
        lists["k{i}"] = items;
        items = [0];
        lists["k{i}"] = append(lists["k{i}"], 5);
    }

    let mut groups: map<string, Group> = {};
    fill(groups);

    let mut nested: map<string, map<string, i32>> = {};
    nested["x"] = {"one": 1};
    nested["x"]["two"] = 2;

    let mut some: map<string, Option<list<i32>>> = {};
    for (i in range(0, 20)) some["s{i}"] = Some([i, 9]);

    let mut tagged: map<string, Tagged> = {};
    for (i in range(0, 20)) tagged["t{i}"] = Tagged { tag: Some(i), items: [i, 3] };

    let mut callbacks: map<string, fn(i32) -> i32> = {};
    let step = 4;
    callbacks["add"] = fn(n: i32) -> i32 => n + step;
    let add = callbacks["add"];

    let churn = range(0, 1000).map(fn(n: i32) -> string => "text{n}");
    let held = match (some["s7"]) {
        Some(items) => items[0] + items[1]
        None => 0
    };

    let list = lists["k30"];
    let found = groups["g33"];
    echo("{list[0]} {list[2]} {found.name} {found.members[1]} {len(groups)}");
    let inner = nested["x"];
    let two = inner["two"];
    let item = tagged["t9"].items[0];
    echo("{two} {len(inner)} {held} {item} {add(1)} {len(churn)}");
    return 0;
}
"#);
    assert_eq!(output, "30 5 n33 n332 40\n2 2 16 9 5 1000\n");
}

#[test]
fn reading_or_changing_part_of_a_missing_key_is_still_an_error() {
    let output = run(r#"
struct Point {
    x: i32
}

function main() -> i32 {
    let mut points: map<string, Point> = {};
    let mut lists: map<string, map<string, i32>> = {};

    try {
        let x = points["a"].x;
        echo("{x}");
    } catch (error) {
        echo(error.message);
    }

    try {
        points["a"].x = 1;
    } catch (error) {
        echo(error.message);
    }

    try {
        lists["a"]["b"] = 1;
    } catch (error) {
        echo(error.message);
    }

    echo("{len(points)} {len(lists)}");
    return 0;
}
"#);
    let missing = "map key not found\n";
    assert_eq!(output, format!("{missing}{missing}{missing}0 0\n"));
}

#[test]
fn the_first_of_two_equal_keys_counts_until_it_is_removed() {
    let mut pairs = String::from("\"same\": 1, \"same\": 2");
    for i in 0..20 {
        pairs.push_str(&format!(", \"key{i}\": {i}"));
    }
    let output = run(&format!(
        r#"
function main() -> i32 {{
    let mut values: map<string, i32> = {{{pairs}}};
    let first = values["same"];
    let removed = remove(values, "same");
    let second = values["same"];
    values["new"] = 5;
    let last = values["key19"];
    let added = values["new"];
    echo("{{first}} {{removed}} {{second}} {{last}} {{added}} {{len(values)}}");
    return 0;
}}
"#
    ));
    assert_eq!(output, "1 1 2 19 5 22\n");
}
