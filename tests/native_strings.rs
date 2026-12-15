use std::{path::Path, process::Command};
use xenith::native::{
    check::check,
    codegen::{emit_object, link_host},
    syntax::parse,
};

#[test]
fn compiles_native_string_interpolation() {
    let source =
        "fn main() -> i32 { let name: string = \"xenith\" echo(\"hello {name}\") return 42 }";
    let program = parse(Path::new("src/main.xen"), source).unwrap();
    let typed = check(&program).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&typed, &object).unwrap();
    link_host(&object, &executable).unwrap();
    let output = Command::new(executable).output().unwrap();
    assert_eq!(output.status.code(), Some(42));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "hello xenith\n");
}

fn run(source: &str) -> std::process::Output {
    let program = parse(Path::new("src/main.xen"), source).unwrap();
    let typed = check(&program).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&typed, &object).unwrap();
    link_host(&object, &executable).unwrap();
    Command::new(executable).output().unwrap()
}

#[test]
fn plus_concatenates_strings() {
    let output = run(r#"fn main() -> i32 {
        let mods: string = "SUPER"
        let key: string = "Q"
        let combo: string = mods + "+" + key
        let mut list: string = ""
        let mut i: i32 = 0
        while (i < 3) {
            list = list + "x"
            i = i + 1
        }
        echo(combo)
        echo(list + "!")
        echo("" + "")
        return len(combo)
    }"#);
    assert_eq!(String::from_utf8_lossy(&output.stdout), "SUPER+Q\nxxx!\n\n");
    assert_eq!(output.status.code(), Some(7));
}

#[test]
fn plus_still_rejects_a_string_with_a_number() {
    let program = parse(Path::new("src/main.xen"), r#"fn main() -> i32 { let text: string = "a" + 1 return 0 }"#).unwrap();
    assert!(check(&program).is_err());
}
