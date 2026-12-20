//! Functions that return nothing need neither a result type nor a `return`.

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
fn functions_may_return_nothing() {
    let source = r#"
function greet(name: string) {
    if name == "" { return }
    echo("hi {name}")
}
function count(n: i32) -> null {
    if n > 0 { count(n - 1) echo("{n}") }
}
function main() -> i32 {
    greet("")
    greet("Ama")
    count(2)
    return 0
}
"#;
    assert_eq!(output(source), "hi Ama\n1\n2\n");
}
