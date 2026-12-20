//! A minus sign works the same with and without spaces around it.

use std::{path::Path, process::Command};

#[test]
fn minus_signs_negate_and_subtract() {
    let source = r#"
struct Point { x: float = -1.5, y: float = -0.25 }
const GRAVITY: float = -9.5;
function less(n: i32) -> i32 { return n -1; }
function main() -> i32 {
    let a = -50.0;
    let b = (2.0 -0.5)-1.0;
    let items: list<float> = [-1.0, 2.0, -3.25];
    let point = Point {};
    echo("{a} {b} {items[0] - items[2]} {point.x} {GRAVITY}");
    let n = 5;
    echo("{2 -1} {n-1} {n -1} {n - 1} {-n} {-n-1} {n--1} {less(3)} {-less(3)} {-point.x}");
    let smallest = -2147483648;
    let wide = -9223372036854775808i64;
    echo("{smallest} {wide} {-0x10} {- 7} {3*-2}");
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
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "-50.0 0.5 2.25 -1.5 -9.5\n1 4 4 4 -5 -6 6 2 -2 1.5\n\
         -2147483648 -9223372036854775808 -16 -7 -6\n"
    );
}
