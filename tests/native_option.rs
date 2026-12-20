//! The built-in `Option<T>`: `Some(value)` or `None`, written without the
//! enum's name wherever the expected type is known.

use std::{path::Path, process::Command};
use xenith::native::{
    check::check,
    codegen::{emit_object, link_host},
    syntax::parse,
};

fn run(source: &str) -> std::process::Output {
    let program = parse(Path::new("main.xen"), source).unwrap();
    let typed = check(&program).unwrap_or_else(|errors| panic!("{errors:?}"));
    let directory = tempfile::tempdir().unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&typed, &object).unwrap();
    link_host(&object, &executable).unwrap();
    Command::new(executable).output().unwrap()
}

fn errors(source: &str) -> Vec<String> {
    let program = parse(Path::new("main.xen"), source).unwrap();
    check(&program)
        .err()
        .unwrap_or_default()
        .into_iter()
        .map(|error| error.message)
        .collect()
}

#[test]
fn optional_fields_arguments_returns_and_matches() {
    let output = run(r#"
    struct Rule { app: string, title: Option<string> = None, float: bool = false, workspace: Option<i64> = None }
    fn describe(rule: Rule) -> string {
        let title: string = match rule.title {
            Some(text) => text
            None => "(any title)"
        };
        let workspace: i64 = match rule.workspace {
            Some(number) => number
            None => 0
        };
        return "{rule.app} {title} float={rule.float} ws={workspace}";
    }
    fn first_word(text: string) -> Option<string> {
        if (len(text) == 0) { return None; }
        return Some(text);
    }
    fn main() -> i32 {
        echo(describe(Rule { app: "com.apple.finder" }));
        echo(describe(Rule { app: "Safari", title: Some("Downloads"), float: true, workspace: Some(3) }));
        let nothing: Option<string> = first_word("");
        if (nothing == None) { echo("empty is None"); }
        let values: list<Option<i64>> = [Some(1), None, Some(3)];
        let mut total: i64 = 0;
        for (value in values) {
            total = total + match value {
                Some(n) => n
                None => 0
            };
        }
        echo("total {total}");
        return 0;
    }"#);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "com.apple.finder (any title) float=false ws=0\nSafari Downloads float=true ws=3\nempty is None\ntotal 4\n"
    );
}

#[test]
fn optional_values_report_mistakes() {
    let found = errors("fn main() -> i32 { let x: Option<string> = Some(3); return 0; }");
    assert!(found.iter().any(|m| m.contains("`Some` expects `string`, found `i32`")), "{found:?}");
    let found = errors("fn main() -> i32 { let x: Option<i32> = Some(1, 2); return 0; }");
    assert!(found.iter().any(|m| m.contains("takes 1 value")), "{found:?}");
    let found = errors("fn size() -> i32 { return 4; } struct G { gaps: Option<i32> = Some(size()) } fn main() -> i32 { return 0; }");
    assert!(found.iter().any(|m| m.contains("must be a constant")), "{found:?}");
}

#[test]
fn a_program_with_its_own_option_keeps_it() {
    let output = run(r#"
    enum Option { Yes, No }
    fn main() -> i32 {
        let answer: Option = Option::Yes;
        return match answer {
            Option::Yes => 42
            Option::No => 1
        };
    }"#);
    assert_eq!(output.status.code(), Some(42));
}
