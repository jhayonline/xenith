use std::{path::Path, process::Command};
use xenith::native::{
    check::check,
    codegen::{emit_object, link_host},
    syntax::parse,
};

#[test]
fn rejects_mutable_closure_captures() {
    let source = "fn main() -> i32 { let mut n: i32 = 1; let f: fn(i32) -> i32 = fn(x: i32) -> i32 => x + n; return f(1); }";
    let program = parse(Path::new("main.xen"), source).unwrap();
    let errors = check(&program).expect_err("mutable captures should be rejected");
    assert!(
        errors
            .iter()
            .any(|error| error.message.contains("capture mutable binding `n`")),
        "{errors:?}"
    );
}

#[test]
fn compiles_string_native_closure_captures() {
    let source = "fn main() -> i32 { let prefix: string = \"x\"; let f: fn(i32) -> string = fn(x: i32) -> string => prefix; echo(f(1)); return 0; }";
    let program = parse(Path::new("main.xen"), source).unwrap();
    let checked = check(&program).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let object = dir.path().join("main.o");
    emit_object(&checked, &object).unwrap();
    let executable = dir.path().join("main");
    link_host(&object, &executable).unwrap();
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(0));
}

#[test]
fn compiles_struct_native_closure_captures() {
    let source = "struct Pair { first: i32, second: i32 } fn main() -> i32 { let pair: Pair = Pair { first: 40, second: 1 }; let f: fn(i32) -> i32 = fn(x: i32) -> i32 => pair.first + pair.second + x; return f(1); }";
    let program = parse(Path::new("main.xen"), source).unwrap();
    let checked = check(&program).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let object = dir.path().join("main.o");
    emit_object(&checked, &object).unwrap();
    let executable = dir.path().join("main");
    link_host(&object, &executable).unwrap();
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(42));
}

#[test]
fn compiles_tuple_native_closure_captures() {
    let source = "fn main() -> i32 { let pair: tuple<i32, i32> = (40, 1); let f: fn(i32) -> i32 = fn(x: i32) -> i32 => pair[0] + pair[1] + x; return f(1); }";
    let program = parse(Path::new("main.xen"), source).unwrap();
    let checked = check(&program).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let object = dir.path().join("main.o");
    emit_object(&checked, &object).unwrap();
    let executable = dir.path().join("main");
    link_host(&object, &executable).unwrap();
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(42));
}

#[test]
fn compiles_native_named_function_values_and_indirect_calls() {
    let source = "fn add(value: i32) -> i32 { return value + 2; } fn main() -> i32 { let f: fn(i32) -> i32 = add; return f(40); }";
    let program = parse(Path::new("src/main.xen"), source).unwrap();
    let typed = check(&program).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&typed, &object).unwrap();
    link_host(&object, &executable).unwrap();
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(42));
}

#[test]
fn compiles_native_anonymous_non_capturing_closures() {
    let source =
        "fn main() -> i32 { let f: fn(i32) -> i32 = fn(x: i32) -> i32 => x + 1; return f(41); }";
    let dir = tempfile::tempdir().unwrap();
    let source_path = dir.path().join("main.xen");
    std::fs::write(&source_path, source).unwrap();
    let program = parse(&source_path, source).unwrap();
    let checked = check(&program).unwrap();
    let object = dir.path().join("main.o");
    emit_object(&checked, &object).unwrap();
    let executable = dir.path().join("main");
    link_host(&object, &executable).unwrap();
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(42));
}

#[test]
fn compiles_native_capturing_closures() {
    let source = "fn main() -> i32 { let n: i32 = 41; let f: fn(i32) -> i32 = fn(x: i32) -> i32 => x + n; return f(1); }";
    let dir = tempfile::tempdir().unwrap();
    let source_path = dir.path().join("main.xen");
    std::fs::write(&source_path, source).unwrap();
    let program = parse(&source_path, source).unwrap();
    let checked = check(&program).unwrap();
    let object = dir.path().join("main.o");
    emit_object(&checked, &object).unwrap();
    let executable = dir.path().join("main");
    link_host(&object, &executable).unwrap();
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(42));
}

#[test]
fn compiles_closure_capturing_an_inferred_local() {
    let source = "fn main() -> i32 { let value = 41; let get: fn() -> i32 = fn() -> i32 => value + 1; return get(); }";
    let program = parse(Path::new("main.xen"), source).unwrap();
    let checked = check(&program).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&checked, &object).unwrap();
    link_host(&object, &executable).unwrap();
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(42));
}

#[test]
fn compiles_closure_capturing_an_inferred_collection_result() {
    let source = "fn main() -> i32 { let values = map([41], fn(value: i32) -> i32 => value + 1); let get: fn() -> i32 = fn() -> i32 => values[0]; return get(); }";
    let program = parse(Path::new("main.xen"), source).unwrap();
    let checked = check(&program).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&checked, &object).unwrap();
    link_host(&object, &executable).unwrap();
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(42));
}

#[test]
fn compiles_nested_closure_capturing_outer_closure_parameter() {
    let source = "fn make() -> fn(i32) -> fn() -> i32 { return fn(value: i32) -> fn() -> i32 => fn() -> i32 => value + 1; } fn main() -> i32 { let outer: fn(i32) -> fn() -> i32 = make(); let inner: fn() -> i32 = outer(41); return inner(); }";
    let program = parse(Path::new("main.xen"), source).unwrap();
    let checked = check(&program).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&checked, &object).unwrap();
    link_host(&object, &executable).unwrap();
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(42));
}

#[test]
fn compiles_closure_capturing_an_interpolated_name() {
    let source = "fn main() -> i32 { let label = \"ready\"; let get: fn() -> string = fn() -> string => \"status: {label}\"; echo(get()); return 42; }";
    let program = parse(Path::new("main.xen"), source).unwrap();
    let checked = check(&program).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&checked, &object).unwrap();
    link_host(&object, &executable).unwrap();
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(42));
}

#[test]
fn string_literals_escape_quotes_and_braces() {
    let source = r#"fn main() -> i32 {
        let value = "quote: \"x\", braces: {{name}}";
        if (value == "quote: \"x\", braces: {{name}}") { return 42; }
        return 1;
    }"#;
    let program = parse(Path::new("main.xen"), source).unwrap();
    let checked = check(&program).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&checked, &object).unwrap();
    link_host(&object, &executable).unwrap();
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(42));
}

#[test]
fn compiles_closure_capturing_a_for_in_binding() {
    let source = "fn main() -> i32 { for (item in [\"ready\"]) { let get: fn() -> string = fn() -> string => item; echo(get()); } return 42; }";
    let program = parse(Path::new("main.xen"), source).unwrap();
    let checked = check(&program).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&checked, &object).unwrap();
    link_host(&object, &executable).unwrap();
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(42));
}

#[test]
fn compiles_native_closure_captures_with_arc_cleanup() {
    let source = "fn main() -> i32 { let values: list<i32> = [41]; let f: fn() -> i32 = fn() -> i32 => values[0]; return f(); }";
    let dir = tempfile::tempdir().unwrap();
    let source_path = dir.path().join("main.xen");
    std::fs::write(&source_path, source).unwrap();
    let program = parse(&source_path, source).unwrap();
    let checked = check(&program).unwrap();
    let object = dir.path().join("main.o");
    emit_object(&checked, &object).unwrap();
    let object_bytes = std::fs::read(&object).unwrap();
    assert!(
        object_bytes
            .windows(b"xenith_closure_set_descriptor".len())
            .any(|window| window == b"xenith_closure_set_descriptor")
    );
    let executable = dir.path().join("main");
    link_host(&object, &executable).unwrap();
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(41));
}

#[test]
fn preserves_closure_environment_across_repeated_function_calls() {
    let source = "function apply(f: fn() -> i32) -> i32 { return f(); } function main() -> i32 { let values: list<i32> = [41]; let f: fn() -> i32 = fn() -> i32 => values[0]; return apply(f) + apply(f) - 82; }";
    let dir = tempfile::tempdir().unwrap();
    let source_path = dir.path().join("main.xen");
    std::fs::write(&source_path, source).unwrap();
    let program = parse(&source_path, source).unwrap();
    let checked = check(&program).unwrap();
    let object = dir.path().join("main.o");
    emit_object(&checked, &object).unwrap();
    let executable = dir.path().join("main");
    link_host(&object, &executable).unwrap();
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(0));
}

#[test]
fn preserves_closure_environment_when_returned_from_a_function() {
    let source = "function make() -> fn() -> i32 { let values: list<i32> = [41]; return fn() -> i32 => values[0]; } function main() -> i32 { let f: fn() -> i32 = make(); return f(); }";
    let dir = tempfile::tempdir().unwrap();
    let source_path = dir.path().join("main.xen");
    std::fs::write(&source_path, source).unwrap();
    let program = parse(&source_path, source).unwrap();
    let checked = check(&program).unwrap();
    let object = dir.path().join("main.o");
    emit_object(&checked, &object).unwrap();
    let executable = dir.path().join("main");
    link_host(&object, &executable).unwrap();
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(41));
}

#[test]
fn preserves_nested_closure_environments() {
    let source = "function make() -> fn() -> fn() -> i32 { let base: i32 = 40; return fn() -> fn() -> i32 => fn() -> i32 => base + 2; } function main() -> i32 { let outer: fn() -> fn() -> i32 = make(); let inner: fn() -> i32 = outer(); return inner(); }";
    let dir = tempfile::tempdir().unwrap();
    let source_path = dir.path().join("main.xen");
    std::fs::write(&source_path, source).unwrap();
    let program = parse(&source_path, source).unwrap();
    let checked = check(&program).unwrap();
    let object = dir.path().join("main.o");
    emit_object(&checked, &object).unwrap();
    let executable = dir.path().join("main");
    link_host(&object, &executable).unwrap();
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(42));
}

#[test]
fn balances_temporary_collection_arguments() {
    let source = "function first(values: list<i32>) -> i32 { return values[0]; } function main() -> i32 { return first([41]) + first([1]); }";
    let dir = tempfile::tempdir().unwrap();
    let source_path = dir.path().join("main.xen");
    std::fs::write(&source_path, source).unwrap();
    let program = parse(&source_path, source).unwrap();
    let checked = check(&program).unwrap();
    let object = dir.path().join("main.o");
    emit_object(&checked, &object).unwrap();
    let executable = dir.path().join("main");
    link_host(&object, &executable).unwrap();
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(42));
}

#[test]
fn compiles_deeply_nested_expressions_on_a_small_caller_stack() {
    // Each nesting level of an expression is a recursive call into codegen's
    // `lower`, whose debug-build frame is around 100 KB. Test threads get 2 MB,
    // so a ten-term condition used to abort the whole test binary. Forty terms
    // is well past that and inside what parse and check manage on 2 MB.
    let condition = vec!["x == 1i64"; 40].join(" && ");
    let source = format!(
        "fn main() -> i32 {{ let x: i64 = 1i64; if ({condition}) {{ return 42; }} return 1; }}"
    );
    let program = parse(Path::new("main.xen"), &source).unwrap();
    let typed = check(&program).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    let compile = std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(move || emit_object(&typed, &object).map(|_| object))
        .unwrap();
    let object = compile.join().unwrap().unwrap();
    link_host(&object, &executable).unwrap();
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(42));
}

#[test]
fn program_functions_named_like_std_config_exports_are_called() {
    // Codegen used to compile these names as the std::config shortcuts
    // whatever the program defined, so a user's load_config silently opened a
    // configuration file and close_config failed in the Cranelift verifier.
    let source = r#"
    fn load_config(path: string) -> string { return path; }
    fn close_config(code: i32) -> i32 { return code + 1; }
    fn required_config(a: i32, b: i32) -> i32 { return a * b; }
    fn config_string(text: string) -> i32 { return len(text); }
    fn config_i32(x: i32) -> i32 { return x + 2; }
    fn config_i64(x: i64) -> i64 { return x + 3i64; }
    fn config_bool(x: bool) -> bool { return !x; }
    fn main() -> i32 {
        if (load_config("abc") == "abc") { } else { return 1; }
        if (close_config(1) != 2) { return 2; }
        if (required_config(6, 7) != 42) { return 3; }
        if (config_string("four") != 4) { return 4; }
        if (config_i32(1) != 3) { return 5; }
        if (config_i64(1i64) != 4i64) { return 6; }
        if (config_bool(true)) { return 7; }
        return 42;
    }"#;
    let program = parse(Path::new("main.xen"), source).unwrap();
    let typed = check(&program).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    emit_object(&typed, &object).unwrap();
    link_host(&object, &executable).unwrap();
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(42));
}

#[test]
fn calling_a_closure_keeps_the_list_it_captured() {
    let source = r#"fn main() -> i32 {
        let items: list<i32> = [20, 22];
        let sum: fn(i32) -> i32 = fn(extra: i32) -> i32 => items[0] + items[1] + extra;
        let mut total = 0;
        for (turn in range(0, 5)) {
            total = sum(turn);
            let other: list<i32> = [7, 7];
            if (len(other) != 2) { return 1; }
        }
        return items[0] + items[1] + total - 46;
    }"#;
    let program = parse(Path::new("main.xen"), source).unwrap();
    let checked = check(&program).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let object = directory.path().join("main.o");
    emit_object(&checked, &object).unwrap();
    let executable = directory.path().join("main");
    link_host(&object, &executable).unwrap();
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(42));
}

#[test]
fn functions_are_values_in_lists_maps_and_tuples() {
    let source = r#"
function double(n: i32) -> i32 { return n * 2; }
function add_one(n: i32) -> i32 { return n + 1; }

function main() -> i32 {
    let steps = [double, add_one];
    let named = { "double": double };
    let pair = (add_one, 3);

    let mut total = 5;
    for (step in steps) total = step(total);

    let by_name = named["double"];
    let first = pair[0];
    return by_name(total) + first(pair[1]);
}
"#;
    let program = parse(Path::new("main.xen"), source).unwrap();
    let checked = check(&program).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let object = dir.path().join("main.o");
    emit_object(&checked, &object).unwrap();
    let executable = dir.path().join("main");
    link_host(&object, &executable).unwrap();
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(26));
}

#[test]
fn list_and_map_literals_hold_any_kind_of_value() {
    let source = r#"
struct Item {
    name: string,
    tags: list<string>
}

function name_of(item: Item) -> string { return item.name + "!"; }

function fails() -> string {
    panic("no");
    return "";
}

function round(n: i32) -> i32 {
    let items = [("a{n}", n), ("b{n}", n + 1)];
    let go = fn(n: i32) -> i32 => n + 1;
    let item = Item {
        name: "x{n}",
        tags: ["t{n}"]
    };

    let numbers = [go(1), items[1][1], len(items)];
    let lengths = [len(items), len("abc")];
    let nested = [append(["{n}"], "z"), item.tags];
    let texts = [items[0][0], item.name, name_of(item), item.tags[0]];
    let by_key = { items[0][0]: texts[1], "{n}k": name_of(item), "c": items[1][0] };
    let lists = { "b": append(item.tags, "u"), "a": item.tags };

    let mut total = numbers[0] + numbers[2] + lengths[1] + len(nested[0]) + len(lists["b"]);
    for (text in texts) total += len(text);
    for (key, text in by_key) total += len(key) + len(text);

    try {
        let broken = ["{n}a", fails()];
        total += len(broken);
    } catch (error) {
        total += 1;
    }
    try {
        let broken = { "{n}a": "{n}b", "{n}c": fails() };
        total += len(broken);
    } catch (error) {
        total += 1;
    }

    return total;
}

function main() -> i32 {
    let expected = round(1000);
    for (n in range(1000, 1200)) if (round(n) != expected) return 1;

    return expected;
}
"#;
    let program = parse(Path::new("main.xen"), source).unwrap();
    let checked = check(&program).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let object = dir.path().join("main.o");
    emit_object(&checked, &object).unwrap();
    let executable = dir.path().join("main");
    link_host(&object, &executable).unwrap();
    let output = Command::new(executable).output().unwrap();
    assert_eq!(output.status.code(), Some(61), "{}", String::from_utf8_lossy(&output.stderr));
}
