use std::{path::Path, process::Command};
use xenith::native::{check::check, syntax::parse};

fn assert_error(source: &str, fragment: &str) {
    let program = parse(Path::new("src/main.xen"), source).expect("source should parse");
    let errors = check(&program).expect_err("source should not type-check");
    assert!(
        errors.iter().any(|error| error.message.contains(fragment)),
        "{errors:?}"
    );
}

fn build_source(source: &str) -> (tempfile::TempDir, std::path::PathBuf) {
    let program = parse(Path::new("src/main.xen"), source).unwrap();
    let typed = check(&program).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let object = directory.path().join("main.o");
    let executable = directory.path().join("main");
    xenith::native::codegen::emit_object(&typed, &object).unwrap();
    xenith::native::codegen::link_host(&object, &executable).unwrap();
    (directory, executable)
}

#[test]
fn rejects_inhomogeneous_literals_and_writes() {
    assert_error(
        "fn main() -> i32 { let values = [1, true]; return 0; }",
        "list elements must have the same type",
    );
    assert_error(
        "fn main() -> i32 { let mut values: list<i32> = [1, 2]; values[0] = true; return 0; }",
        "indexed assignment type mismatch",
    );
    assert_error(
        "fn main() -> i32 { let values: map<i32, i32> = {1: 2}; return 0; }",
        "map keys must be string",
    );
}

#[test]
fn executes_list_map_and_bytes_access_and_mutation() {
    let (_directory, executable) = build_source(
        "fn main() -> i32 { let mut values: list<i32> = [1, 2]; values[1] = 40; let mut names: map<string, i32> = {\"answer\": 1}; names[\"answer\"] = 2; let raw: bytes = bytes(\"*\"); return values[1] + names[\"answer\"] + raw[0] - 42; }",
    );
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(42));
}

#[test]
fn accepts_explicitly_typed_empty_collections() {
    let (_directory, executable) = build_source(
        "fn main() -> i32 { let xs: list<i32> = []; let names: map<string, i32> = {}; return 42; }",
    );
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(42));
}

#[test]
fn rejects_invalid_collection_operations_statically() {
    assert!(
        parse(
            Path::new("main.xen"),
            "fn main() -> i32 { let raw: bytes = bytes(123); return 0; }"
        )
        .is_err()
    );
    assert_error(
        "fn main() -> i32 { let outer = [[1]]; outer[0][0] = 2; return 0; }",
        "immutable binding `outer`",
    );
    assert_error(
        "fn main() -> i32 { let mut raw: bytes = bytes(\"x\"); if (true) { raw[\"bad\"] = 1; } return 0; }",
        "bytes index must be i32",
    );
}

#[test]
fn compiles_parenthesized_if_and_for_conditions() {
    let (_directory, executable) = build_source(
        "fn main() -> i32 { let mut total: i32 = 0; if (1 < 2) { total = 40; } for (let mut i: i32 = 0; i < 1; i = i + 1) { total = total + 2; } return total; }",
    );
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(42));
}

#[test]
fn compiles_native_floating_point_arithmetic() {
    let (_directory, executable) = build_source(
        "fn main() -> i32 { let value: float = 1.5 * 4.0; if (value > 5.0) { return 42; } else { return 0; } }",
    );
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(42));
}

#[test]
fn compiles_native_null_values_and_equality() {
    let (_directory, executable) = build_source(
        "fn main() -> i32 { let value: null = null; if (value == null) { return 42; } else { return 0; } }",
    );
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(42));
}

#[test]
fn compiles_native_tuples_and_indexing() {
    let (_directory, executable) = build_source(
        "fn main() -> i32 { let pair: tuple<i32, i32> = (40, 2); return pair[1] + pair[0]; }",
    );
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(42));
}

#[test]
fn compiles_native_collection_lengths() {
    let (_directory, executable) = build_source(
        "fn main() -> i32 { let values: list<i32> = [1, 2]; let names: map<string, i32> = {\"a\": 1}; let raw: bytes = bytes(\"ab\"); return len(values) + len(names) + len(raw) + len(\"x\") - 3; }",
    );
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(3));
}

#[test]
fn compiles_native_typed_list_append() {
    let (_directory, executable) = build_source(
        "fn main() -> i32 { let values: list<i32> = [40]; let grown: list<i32> = append(values, 2); return grown[1] + len(grown) - 4; }",
    );
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(0));
}

#[test]
fn compiles_native_typed_map_remove() {
    let (_directory, executable) = build_source(
        "fn main() -> i32 { let names: map<string, i32> = {\"a\": 1, \"b\": 2}; let removed: i32 = remove(names, \"a\"); return removed + len(names); }",
    );
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(2));
}

#[test]
fn compiles_native_typed_map_contains() {
    let (_directory, executable) = build_source(
        "fn main() -> i32 { let names: map<string, i32> = {\"a\": 1}; if (contains(names, \"a\")) { return 7; } return 3; }",
    );
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(7));
}

#[test]
fn compiles_native_collection_iteration() {
    let (_directory, executable) = build_source(
        "fn main() -> i32 { let values: list<i32> = [1, 2, 3]; let mut total: i32 = 0; for (value in values) { total = total + value; } return total; }",
    );
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(6));
}

#[test]
fn compiles_native_map_iteration_empty_body() {
    let (_directory, executable) = build_source(
        "fn main() -> i32 { let names: map<string, i32> = {\"b\": 1, \"a\": 2}; let mut total: i32 = 0; for (key in names) { total = total + len(key); } return total; }",
    );
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(2));
}

#[test]
fn native_map_iteration_is_lexical_by_key() {
    let (_directory, executable) = build_source(
        "fn main() -> i32 { let names: map<string, i32> = {\"b\": 1, \"a\": 2}; for (key in names) { if (key == \"a\") { return 42; } return 7; } return 0; }",
    );
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(42));
}

#[test]
fn append_preserves_existing_aliases() {
    let (_directory, executable) = build_source(
        "fn main() -> i32 { let values: list<i32> = [40]; let alias: list<i32> = values; let grown: list<i32> = append(values, 2); return alias[0] + len(grown) - 41; }",
    );
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(1));
}

#[test]
fn native_managed_nested_collection_values_survive_map_and_append() {
    let (_directory, executable) = build_source(
        "fn main() -> i32 { let inner: list<i32> = [40]; let groups: map<string, list<i32>> = {\"answer\": inner}; let base: list<list<i32>> = []; let grown: list<list<i32>> = append(base, inner); return groups[\"answer\"][0] + grown[0][0] - 80; }",
    );
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(0));
}

#[test]
fn native_managed_map_values_can_be_reassigned() {
    let (_directory, executable) = build_source(
        "fn main() -> i32 { let old: list<i32> = [1]; let mut groups: map<string, list<i32>> = {\"value\": old}; let replacement: list<i32> = [41]; groups[\"value\"] = replacement; return groups[\"value\"][0] + old[0] - 42; }",
    );
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(0));
}

#[test]
fn native_nested_string_values_are_owned_by_collections() {
    let (_directory, executable) = build_source(
        "fn main() -> i32 { let names: list<string> = [\"Ada\"]; let words: map<string, string> = {\"name\": \"Grace\"}; if (names[0] == \"Ada\" && words[\"name\"] == \"Grace\") { return 42; } return 0; }",
    );
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(42));
}

#[test]
fn native_net_module_binds_and_closes_a_tcp_listener() {
    let (_directory, executable) = build_source(
        "fn main() -> i32 { let listener: i64 = tcp_bind(\"127.0.0.1:0\", 8i64); tcp_close(listener); return 42; }",
    );
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(42));
}

#[test]
fn range_loops_from_start_up_to_end() {
    let (_directory, executable) = build_source(
        r#"fn main() -> i32 {
            let mut total: i32 = 0;
            let mut count: i32 = 0;
            for (i in range(1, 10)) {
                total = total + i;
                count = count + 1;
            }
            if (total != 45) { return 1; }
            if (count != 9) { return 2; }
            let mut wide: i64 = 0i64;
            for (i in range(1i64, 4i64)) { wide = wide + i; }
            if (wide != 6i64) { return 3; }
            let values: list<i32> = range(0, 3);
            if (len(values) != 3) { return 4; }
            if (values[2] != 2) { return 5; }
            if (len(range(5, 5)) != 0) { return 6; }
            if (len(range(5, 1)) != 0) { return 7; }
            let mut negative: i32 = 0;
            for (i in range(-2, 1)) { negative = negative + i; }
            if (negative != -3) { return 8; }
            return 42;
        }"#,
    );
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(42));
}

#[test]
fn range_needs_two_integers_of_one_type() {
    assert_error(r#"fn main() -> i32 { let r = range("a", 3); return 0; }"#, "range expects two integers");
    assert_error("fn main() -> i32 { let r = range(1i32, 3i64); return 0; }", "range expects two integers");
    assert_error("fn main() -> i32 { let r = range(1); return 0; }", "range expects a start and an end");
}

#[test]
fn a_program_function_named_range_takes_precedence() {
    let (_directory, executable) = build_source(
        "fn range(a: i32, b: i32) -> i32 { return a * b; }\nfn main() -> i32 { return range(6, 7); }",
    );
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(42));
}

#[test]
fn managed_fields_after_nested_aggregates_are_released_correctly() {
    // Lanes after a nested enum, struct or tuple were counted twice, so a
    // list field behind one was looked for past the end of the value and the
    // compiler panicked.
    let (_directory, executable) = build_source(
        r#"enum Dir { Left, Right }
        struct Pair { a: i32, b: i32 }
        struct Notch { on: bool, side: Dir, apps: list<string> }
        struct Holder { pair: Pair, names: list<string> }
        fn main() -> i32 {
            let notch: Notch = Notch { on: true, side: Dir::Left, apps: ["a", "b"] };
            let holder: Holder = Holder { pair: Pair { a: 1, b: 2 }, names: ["x"] };
            let nested: tuple<tuple<i32, i32>, list<string>> = ((1, 2), ["y", "z"]);
            echo("checkpoint");
            return len(notch.apps) + len(holder.names) + len(nested[1]);
        }"#,
    );
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(5));
}
