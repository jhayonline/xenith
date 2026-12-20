//! `i32`, `i64` and `float` convert between numbers.

use std::{path::Path, process::Command};

#[test]
fn numbers_convert_both_ways() {
    let source = r#"
function same<T>(value: T) -> T { return value; }
function main() -> i32 {
    let n = 7;
    let wide = 5000000000i64;
    echo("{float(n) / 2.0} {float(wide)} {float(1.5)} {i32(2.9)} {i32(-2.9)} {i64(10000000000.0)}");
    let halves = [float(n), float(n + 1)];
    let half = fn() -> float => float(n) * 0.5;
    echo("{halves[1]} {half()} {same(float(n))} {i32(float(n) * 0.5)}");
    try { echo("{i32(3000000000.0)}"); } catch (problem) { echo(problem.message); }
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
    let text = String::from_utf8_lossy(&output.stdout);
    let lines: Vec<_> = text.lines().collect();
    assert_eq!(lines[0], "3.5 5000000000.0 1.5 2 -2 10000000000");
    assert_eq!(lines[1], "8.0 3.5 7.0 3");
    assert!(lines[2].contains("overflow") || lines[2].contains("range"), "{}", lines[2]);
}
