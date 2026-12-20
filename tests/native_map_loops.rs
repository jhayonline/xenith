//! `for (key, value in map)` goes over the keys and values of a map.

use std::{path::Path, process::Command};

#[test]
fn loops_give_keys_and_values() {
    let source = r#"
function main() -> i32 {
    let scores = {"b": 2, "a": 1};
    let mut total = 0;
    for (key, value in scores) {
        if (key == "b") { skip; }
        total = total + value;
        echo("{key} {value}");
    }
    let groups = {"x": ["o" + "ne", "two"], "y": ["three"]};
    for (key, items in groups) {
        for (other, value in scores) { total = total + value * len(items); }
        let first = fn() -> string => items[0] + key;
        echo(first());
    }
    echo("{total}");
    return 0;
}
"#;
    let program = xenith::native::syntax::parse(Path::new("main.xen"), source).unwrap();
    let checked = xenith::native::check::check(&program).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let object = directory.path().join("main.o");
    xenith::native::codegen::emit_object(&checked, &object).unwrap();
    let executable = directory.path().join("main");
    xenith::native::codegen::link_host(&object, &executable).unwrap();
    let output = Command::new(executable).output().unwrap();
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    let mut lines: Vec<&str> = text.lines().collect();
    lines.sort();
    assert_eq!(lines, ["10", "a 1", "onex", "threey"]);
}
