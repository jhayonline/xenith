//! Calls, checks and reference counts that the compiler leaves out must not be missed.

use std::{path::Path, process::Command};

/// Runs a program and gives what it prints.
fn run(source: &str) -> String {
    let program = xenith::native::syntax::parse(Path::new("main.xen"), source).unwrap();
    let checked = xenith::native::check::check(&program).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let object = directory.path().join("main.o");
    xenith::native::codegen::emit_object(&checked, &object).unwrap();
    let executable = directory.path().join("main");
    xenith::native::codegen::link_host(&object, &executable).unwrap();
    // Freed memory is overwritten, so that using it afterwards shows.
    let output = Command::new(executable)
        .env("MallocScribble", "1")
        .env("MALLOC_PERTURB_", "85")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn closures_capture_loop_variables_and_generic_values() {
    let output = run(r#"
function above<T>(items: list<i32>, limit: i32, extra: T) -> i32 {
    return len(items.filter(fn(n: i32) -> bool => n > limit));
}
function pick<T>(value: T) -> fn(i32) -> T { return fn(n: i32) -> T => value; }

function main() -> i32 {
    let numbers: list<i32> = [1, 20, 3, 40];
    for (i in range(0, 3)) {
        let limit = i * 10;
        let kept = numbers.filter(fn(n: i32) -> bool => n > limit);
        let more = numbers.map(fn(n: i32) -> i32 => n + i + len(kept));
        echo("{len(kept)} {more[0]}");
    }
    let text = pick("t{1}");
    let number = pick(7);
    echo("{above(numbers, 3, 1.5)} {above(numbers, 1, "x{1}")} {text(1)} {number(1)}");
    return 0;
}
"#
    .replace("{above(numbers, 1, \"x{1}\")}", "{above(numbers, 1, text)}")
    .as_str());
    assert_eq!(output, "4 5\n2 4\n1 4\n2 3 t1 7\n");
}
