//! A variable declared in a block hides one outside it, and only until the block ends.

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
    assert!(output.status.success(), "{:?}", output.status);
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn hidden_variables_keep_their_values() {
    let source = r#"
function main() -> i32 {
    let mut n = 1;
    let mut turns = 0;
    while (turns < 2) {
        turns = turns + 1;
        n = n + 1;
        let mut n = 100;
        n = n + 100;
    }
    if (turns == 2) {
        n = n + 10;
        let n = "a string now";
        echo(n);
    } else { let mut n = 7;
        n = 8; }
    for (i in range(0, 3)) {
        n = n + i;
        let n = n * 1000;
        if (n < 0) { echo("never"); }
    }
    for (n in [5, 6]) { turns = turns + n; }
    try {
        n = n + 1;
        let n = "inside";
        panic(n);
    } catch (n) { echo(n.message); }
    let double = fn(n: i32) -> i32 => n * 2;
    echo("{n} {turns} {double(4)}");
    return 0;
}
"#;
    assert_eq!(output(source), "a string now\ninside\n17 13 8\n");
}

#[test]
fn floats_print_without_an_exponent_unless_they_are_huge_or_tiny() {
    let source = r#"
function main() -> i32 {
    echo("{400.0} {-50.0} {100000.0} {123456789.0} {1234.5} {0.1} {0.0}");
    let huge = 1000000000.0 * 1000000000.0;
    echo("{huge} {1.0 / huge}");
    return 0;
}
"#;
    assert_eq!(
        output(source),
        "400.0 -50.0 100000.0 123456789.0 1234.5 0.1 0.0\n1e+18 1e-18\n"
    );
}
