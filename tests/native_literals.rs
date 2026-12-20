//! Integer literals without a suffix take their type from context: `i64`
//! where an `i64` is needed, `i32` otherwise.

use std::{path::Path, process::Command};
use xenith::native::{
    check::check,
    codegen::{emit_object, link_host},
    syntax::parse,
};

fn run(source: &str) -> Option<i32> {
    let program = parse(Path::new("main.xen"), source).unwrap();
    let typed = check(&program).unwrap_or_else(|errors| panic!("{errors:?}"));
    let directory = tempfile::tempdir().unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&typed, &object).unwrap();
    link_host(&object, &executable).unwrap();
    Command::new(executable).status().unwrap().code()
}

fn assert_error(source: &str, fragment: &str) {
    let program = parse(Path::new("main.xen"), source).unwrap();
    let errors = check(&program).expect_err("source should not type-check");
    assert!(errors.iter().any(|error| error.message.contains(fragment)), "{errors:?}");
}

#[test]
fn literals_take_i64_from_their_context() {
    let source = r#"
    struct Gaps { inner: i64, outer: i64 }
    fn scale(value: i64) -> i64 {
        return value * 2;
    }
    fn main() -> i32 {
        let mut total: i64 = 0;
        for (let mut i: i64 = 1; i < 10; i = i + 1) {
            total = total + i;
        }
        let big: i64 = 5000000000;
        let gaps: Gaps = Gaps { inner: 4, outer: 8 };
        let values: list<i64> = [1, 2, 3];
        let mut steps: i64 = 0;
        for (n in range(1, total)) { steps = steps + 1; }
        let mut slots: list<i64> = [0, 0];
        slots[1] = 7;
        let offset: i64 = -1 + 2 * 3;
        let add_one = fn(x: i64) -> i64 => x + 1;
        if (total != 45) { return 1; }
        if (scale(21) != 42) { return 2; }
        if (big - 4999999958 != 42) { return 3; }
        if (gaps.inner + gaps.outer != 12) { return 4; }
        if (values[2] != 3) { return 5; }
        if (steps != 44) { return 6; }
        if (slots[1] != 7) { return 7; }
        if (offset != 5) { return 8; }
        if (add_one(41) != 42) { return 9; }
        return 42;
    }"#;
    assert_eq!(run(source), Some(42));
}

#[test]
fn a_literal_with_no_context_is_still_i32() {
    assert_eq!(run("fn main() -> i32 { let small = 40; return small + 2; }"), Some(42));
    assert_error(
        "fn wide(value: i64) -> i64 { return value; } fn main() -> i32 { let small = 40; let w: i64 = wide(small); return 0; }",
        "argument 1 to `wide`",
    );
}

#[test]
fn typed_values_of_different_integer_types_still_never_mix() {
    assert_error(
        "fn main() -> i32 { let a: i32 = 1; let b: i64 = 2; let c: i64 = a + b; return 0; }",
        "same type",
    );
    assert_error("fn main() -> i32 { let b: i64 = 5i32; return 0; }", "type mismatch");
}

#[test]
fn enum_payloads_and_methods_take_i64_literals() {
    let source = r#"
    enum Action { Workspace(i64), Close }
    struct Counter { start: i64 }
    fn plus(counter: Counter, amount: i64) -> i64 {
        return counter.start + amount;
    }
    fn workspace(action: Action) -> i64 {
        return match action {
            Action::Workspace(number) => number
            Action::Close => 0
        };
    }
    fn main() -> i32 {
        let actions: list<Action> = [Action::Workspace(3), Action::Close];
        let counter: Counter = Counter { start: 40 };
        if (workspace(actions[0]) != 3) { return 1; }
        if (counter.plus(2) != 42) { return 2; }
        return 42;
    }"#;
    assert_eq!(run(source), Some(42));
}

#[test]
fn map_literal_entries_take_the_annotated_types() {
    let source = r#"
    fn main() -> i32 {
        let scores: map<string, i64> = {"a": 40, "b": 2};
        let wanted: map<string, Option<i64>> = {"x": Some(1), "y": None};
        let total: i64 = scores["a"] + scores["b"];
        if (wanted["y"] != None) { return 1; }
        return i32(total);
    }"#;
    assert_eq!(run(source), Some(42));
}
