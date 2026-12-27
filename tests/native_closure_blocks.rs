//! Closures whose body is a block of statements.

use std::{fs, path::Path, process::Command};
use xenith::native::{check::check, codegen::{emit_object, link_host}, syntax::parse};

fn output(files: &[(&str, &str)]) -> (String, String) {
    let directory = tempfile::tempdir().unwrap();
    for (name, source) in files {
        fs::write(directory.path().join(name), source).unwrap();
    }
    let (program, _) =
        xenith::native::project::load_program(&directory.path().join("main.xen")).unwrap();
    let typed = check(&program).unwrap_or_else(|errors| panic!("{errors:?}"));
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&typed, &object).unwrap();
    link_host(&object, &executable).unwrap();
    let output = Command::new(executable).output().unwrap();
    (
        String::from_utf8(output.stdout).unwrap(),
        String::from_utf8(output.stderr).unwrap(),
    )
}

fn assert_error(source: &str, fragment: &str) {
    let program = parse(Path::new("src/main.xen"), source).expect("source should parse");
    let errors = check(&program).expect_err("source should not type-check");
    assert!(
        errors.iter().any(|error| error.message.contains(fragment)),
        "{errors:?}"
    );
}

#[test]
fn a_block_has_its_own_variables_loops_and_returns() {
    let source = r#"
function main() -> i32 {
    let mut count = 7;
    let limit = 3;
    let sum = fn(items: list<i32>) -> i32 {
        let mut count = 0;

        for (item in items) {
            if (item > limit) return count;
            count += item;
        }

        return count;
    };
    let say = fn(text: string) -> null {
        if (text == "") return null;
        echo("said {text}");
    };

    echo("{sum([1, 2])} {sum([1, 2, 9, 4])} {count}");
    say("");
    say("hi");
    count += 1;
    return 0;
}
"#;
    assert_eq!(output(&[("main.xen", source)]).0, "3 3 7\nsaid hi\n");
}

#[test]
fn blocks_capture_closures_texts_and_receivers_through_several_levels() {
    let source = r#"
struct Request {
    path: string
    tags: list<string>
}

function shout(request: Request) -> string { return "{request.path}!"; }

function logged(name: string, next: fn(Request) -> string) -> fn(Request) -> string {
    return fn(request: Request) -> string {
        let mut tags = "";
        for (tag in request.tags) tags = tags + tag;

        let describe = fn(number: i32) -> string {
            let name = "{name}{number}";
            return "{name} {tags_of(request)} {request.shout()}";
        };

        return "{describe(1)} {tags} ({next(request)})";
    };
}

function tags_of(request: Request) -> i32 { return len(request.tags); }

function main() -> i32 {
    let inner = logged("a", fn(request: Request) -> string => "hello {request.path}");
    let outer = logged("b", inner);
    for (path in ["/x", "/y"]) echo(outer({ path: "{path}", tags: ["t", path] }));
    return 0;
}
"#;
    assert_eq!(
        output(&[("main.xen", source)]).0,
        "b1 2 /x! t/x (a1 2 /x! t/x (hello /x))\nb1 2 /y! t/y (a1 2 /y! t/y (hello /y))\n"
    );
}

#[test]
fn blocks_call_functions_with_mut_parameters_and_handle_errors() {
    let source = r#"
function grow(mut items: list<i32>, by: i32) -> i32 {
    items = append(items, by);
    return len(items);
}

function run(mut total: i32) -> string {
    let work = fn(items: list<i32>, at: i32) -> i32 {
        let mut own = items;
        let size = grow(own, 5);

        try {
            return own[at] + size;
        } catch (error) {
            echo("{error.code} {error.function} {error.line}");
        }

        return -1;
    };

    total = work([1, 2], 2) + work([1], 9);
    return "done";
}

function main() -> i32 {
    let mut total = 0;
    let result = run(total);
    echo("{result} {total}");
    return 0;
}
"#;
    assert_eq!(output(&[("main.xen", source)]).0, "XEN004 closure 13\ndone 7\n");
}

#[test]
fn blocks_in_generic_library_functions_use_the_library_names() {
    let main = r#"
grab { apply } from "library";

function main() -> i32 {
    echo("{apply(4, fn(n: i32) -> i32 { return n * 2; })}");
    echo(apply("a", fn(text: string) -> string { return text + "!"; }));
    return 0;
}
"#;
    let library = r#"
struct Pair {
    left: i32
    right: i32
}

const LIMIT: i32 = 5;

function total(pair: Pair) -> i32 { return pair.left + pair.right + LIMIT; }

function same<T>(value: T) -> T { return value; }

export function apply<T>(value: T, change: fn(T) -> T) -> T {
    let run = fn(input: T) -> T {
        let copy: T = same(input);
        let pair: Pair = { left: 1, right: 2 };

        echo("{total(pair)}");
        return change(copy);
    };

    return run(value);
}
"#;
    assert_eq!(
        output(&[("main.xen", main), ("library.xen", library)]).0,
        "8\n8\n8\na!\n"
    );
}

#[test]
fn an_uncaught_error_in_a_block_says_where_it_is() {
    let source = "function main() -> i32 {\n    let read = fn(items: list<i32>) -> i32 {\n        return items[3];\n    };\n    return read([1]);\n}\n";
    let (_, error) = output(&[("main.xen", source)]);
    assert!(error.contains("in closure at") && error.contains("main.xen:3:21"), "{error}");
}

#[test]
fn blocks_are_checked_like_functions() {
    let body = |body: &str| {
        format!("function main() -> i32 {{ let mut n = 1; let f = fn(a: i32) -> i32 {{ {body} }}; n = f(n); return n; }}")
    };
    assert_error(&body("return n;"), "closures cannot capture mutable binding `n`");
    assert_error(&body("n = 2; return a;"), "closures cannot capture mutable binding `n`");
    assert_error(&body("return \"a\";"), "return type mismatch in `closure`");
    assert_error(&body("let b = a;"), "closure must return");
    assert_error(&body("let a = 2; return a;"), "duplicate binding `a`");
    assert_error(&body("a = 2; return a;"), "immutable binding `a`");
    assert_error(&body("stop; return a;"), "stop outside a loop");
}

#[test]
fn a_closure_needs_an_arrow_or_a_block() {
    let source = "function main() -> i32 { let f = fn() -> i32 return 3; return f(); }";
    let errors = parse(Path::new("main.xen"), source).unwrap_err();
    assert!(errors[0].message.contains("expected `=>` and a value, or a body in braces"), "{errors:?}");
}
