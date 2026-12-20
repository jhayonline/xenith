//! Loops, list access and appending have fast paths in generated code. They must
//! behave exactly like the general ones.

use std::{path::Path, process::Command};

fn output(source: &str) -> String {
    let program = xenith::native::syntax::parse(Path::new("main.xen"), source).unwrap();
    let checked = xenith::native::check::check(&program).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let object = directory.path().join("main.o");
    xenith::native::codegen::emit_object(&checked, &object).unwrap();
    let executable = directory.path().join("main");
    xenith::native::codegen::link_host(&object, &executable).unwrap();
    let output = Command::new(executable).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn appending_never_changes_another_name_for_the_list() {
    let source = r#"
struct Bag { items: list<string> }
function grown(items: list<string>) -> list<string> {
    let mut mine = items;
    mine = append(mine, "grown");
    return mine;
}
function main() -> i32 {
    let mut items: list<string> = [];
    for (i in range(0, 20)) { items = append(items, "item {i}"); }
    let snapshot = items;
    let bag = Bag { items: items };
    items = append(items, items[3]);
    let more = grown(items);
    items = append(items, "last");
    echo("{len(snapshot)} {len(bag.items)} {len(items)} {len(more)}");
    echo("{items[0]}, {items[20]}, {items[21]}, {more[21]}, {snapshot[19]}");
    for (item in snapshot) { if (item == "item 5") { items = append(items, item); } }
    echo("{len(items)} {items[22]}");
    return 0;
}
"#;
    assert_eq!(
        output(source),
        "20 20 22 22\nitem 0, item 3, last, grown, item 19\n23 item 5\n"
    );
}

#[test]
fn appending_keeps_nested_lists_alive() {
    let source = r#"
function row(start: i32) -> list<i32> {
    let mut cells: list<i32> = [];
    for (i in range(start, start + 10)) { cells = append(cells, i); }
    return cells;
}
function main() -> i32 {
    let mut rows: list<list<i32>> = [];
    for (i in range(0, 50)) {
        let cells = row(i);
        rows = append(rows, cells);
    }
    let mut total = 0;
    for (cells in rows) { for (cell in cells) { total = total + cell; } }
    echo("{len(rows)} {total}");
    return 0;
}
"#;
    assert_eq!(output(source), "50 14500\n");
}

#[test]
fn counting_loops_follow_the_rules_of_range() {
    let source = r#"
function main() -> i32 {
    let mut seen = "";
    for (i in range(3, 3)) { seen = seen + "never"; }
    for (i in range(5, 2)) { seen = seen + "never"; }
    for (i in range(-2, 2)) { if (i == 0) { skip; } seen = seen + "{i} "; }
    for (i in range(0, 9)) { if (i == 2) { stop; } for (j in range(i, 2)) { seen = seen + "{i}{j} "; } }
    let start: i64 = 4000000000;
    for (i in range(start, start + 2)) { seen = seen + "{i} "; }
    let mut end = 2;
    for (i in range(0, end)) { end = end + 5; }
    for (i in range(2147483645, 2147483647)) { seen = seen + "{i} "; }
    echo("{seen}{end}");
    try { for (i in range(0, 10 / (end - end))) { echo("never"); } } catch (error) { echo(error.message); }
    return 0;
}
"#;
    assert_eq!(
        output(source),
        "-2 -1 1 00 01 11 4000000000 4000000001 2147483645 2147483646 12\ncannot divide by zero\n"
    );
}

#[test]
fn indexes_are_checked_at_both_ends() {
    let source = r#"
function at(items: list<i32>, index: i32) -> string {
    try { return "{items[index]}"; } catch (error) { return error.message; }
}
function main() -> i32 {
    let items: list<i32> = [10, 20];
    echo("{at(items, 0)}, {at(items, 1)}, {at(items, 2)}, {at(items, -1)}");
    let mut changed: list<i32> = [1, 2];
    try { changed[2] = 9; } catch (error) { echo(error.message); }
    changed[1] = 5;
    let data = bytes("AB");
    echo("{changed[0]}{changed[1]} {data[1]}");
    return 0;
}
"#;
    assert_eq!(
        output(source),
        "10, 20, index out of bounds, index out of bounds\nindex out of bounds\n15 66\n"
    );
}

#[test]
fn appended_temporaries_are_shared_correctly() {
    let source = r#"
function pair(i: i32) -> list<i32> { return [i, i + 1]; }
function main() -> i32 {
    let mut rows: list<list<i32>> = [];
    let mut blobs: list<bytes> = [];
    for (i in range(0, 200)) {
        rows = append(rows, [i]);
        rows = append(rows, pair(i));
        rows = append(rows, rows[0]);
        blobs = append(blobs, bytes("b{i}"));
    }
    let copy = append(rows, [7, 8, 9]);
    let other: list<i32> = [5, 5, 5];
    let mut total = 0;
    for (row in copy) { for (cell in row) { total = total + cell; } }
    echo("{len(rows)} {len(copy)} {total} {len(blobs[199])} {other[0]}");
    return 0;
}
"#;
    assert_eq!(output(source), "600 601 59924 4 5\n");
}

#[test]
fn a_list_can_grow_while_it_is_looped_over() {
    let source = r#"
function main() -> i32 {
    let mut items: list<i32> = [];
    for (i in range(0, 3)) { items = append(items, i); }
    let mut seen = 0;
    for (item in items) {
        seen = seen + 1;
        for (extra in range(0, 50)) { items = append(items, item); }
    }
    echo("{seen} {len(items)} {items[152]}");
    return 0;
}
"#;
    assert_eq!(output(source), "3 153 2\n");
}
