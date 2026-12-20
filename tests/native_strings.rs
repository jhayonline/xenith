use std::{path::Path, process::Command};
use xenith::native::{
    check::check,
    codegen::{emit_object, link_host},
    syntax::parse,
};

#[test]
fn compiles_native_string_interpolation() {
    let source =
        "fn main() -> i32 { let name: string = \"xenith\"; echo(\"hello {name}\"); return 42; }";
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
        let mods: string = "SUPER";
        let key: string = "Q";
        let combo: string = mods + "+" + key;
        let mut list: string = "";
        let mut i: i32 = 0;
        while (i < 3) {
            list = list + "x";
            i = i + 1;
        }
        echo(combo);
        echo(list + "!");
        echo("" + "");
        return len(combo);
    }"#);
    assert_eq!(String::from_utf8_lossy(&output.stdout), "SUPER+Q\nxxx!\n\n");
    assert_eq!(output.status.code(), Some(7));
}

#[test]
fn plus_still_rejects_a_string_with_a_number() {
    let program = parse(Path::new("src/main.xen"), r#"fn main() -> i32 { let text: string = "a" + 1; return 0; }"#).unwrap();
    assert!(check(&program).is_err());
}

#[test]
fn interpolation_takes_any_expression() {
    let output = run(r#"
    struct Bind { mods: string, key: string }
    fn label(bind: Bind) -> string {
        return "{bind.mods}+{bind.key}";
    }
    fn main() -> i32 {
        let bind: Bind = Bind { mods: "SUPER", key: "Q" };
        let gap: i32 = 8;
        let wide: i64 = 5000000000;
        let ratio: float = 0.25;
        let whole: float = 3.0;
        let on: bool = true;
        let names: list<string> = ["a", "b"];
        for (i in range(1, 3)) {
            echo("workspace {i}: {i + 1}");
        }
        echo("{bind.key} {label(bind)} gap={gap} wide={wide}");
        echo("ratio={ratio} whole={whole} on={on} off={!on}");
        echo("len={len(names)} first={names[0]} braces={{literal}}");
        let describe = fn(n: i32) -> string => "{n} of {gap}";
        echo(describe(3));
        return 0;
    }"#);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "workspace 1: 2\nworkspace 2: 3\nQ SUPER+Q gap=8 wide=5000000000\nratio=0.25 whole=3.0 on=true off=false\nlen=2 first=a braces={literal}\n3 of 8\n"
    );
}

fn errors(source: &str) -> Vec<String> {
    match parse(Path::new("src/main.xen"), source) {
        Err(errors) => errors.into_iter().map(|error| error.message).collect(),
        Ok(program) => check(&program)
            .err()
            .unwrap_or_default()
            .into_iter()
            .map(|error| error.message)
            .collect(),
    }
}

#[test]
fn interpolation_reports_what_it_cannot_take() {
    let found = errors(r#"struct Point { x: i32 } fn main() -> i32 { let p: Point = Point { x: 1 }; echo("{p}"); return 0; }"#);
    assert!(found.iter().any(|m| m.contains("cannot interpolate a value of type `Point`")), "{found:?}");
    let found = errors(r#"fn main() -> i32 { echo("{}"); return 0; }"#);
    assert!(found.iter().any(|m| m.contains("interpolation expects an expression")), "{found:?}");
    let found = errors(r#"fn main() -> i32 { let a: i32 = 1; echo("{a a}"); return 0; }"#);
    assert!(found.iter().any(|m| m.contains("unexpected `a` in interpolation")), "{found:?}");
    let found = errors(r#"fn main() -> i32 { echo("{missing}"); return 0; }"#);
    assert!(found.iter().any(|m| m.contains("unknown name `missing`")), "{found:?}");
}
